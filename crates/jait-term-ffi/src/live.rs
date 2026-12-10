//! The long-lived connection to every paired Host (ADR 0011: one socket per
//! client). `connect()` starts one supervisor task per paired Host; each dials
//! (the shared [`handshake::dial`]), runs `jait_host_client::connection::serve_coded`
//! until the socket ends, then reconnects with backoff. The app sees one
//! [`ConnectionState`] per Host. Sockets are never bound to a network (JRAN-138):
//! the OS picks the route, and Kotlin's network callback calls `reconnect_now`.
//!
//! Later tickets (roster, attach, keys) use the crate-private surface:
//! [`Live::add_consumer`] to receive every Host event, [`Live::call`] to send.
//! See `notes/jait-term-ffi.md`, section C5.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jait_host_client::connection::{serve_coded, Event, Handle, Served};
use jait_proto::control::{Call, ClientKind, RequestId, Revision};
use jait_proto::hello::{Hello, ProtocolVersion, RefuseCode};
use tokio::sync::watch;

use crate::changes::{Emitter, TermChange};
use crate::handshake::{self, Endpoint};
use crate::unpair::voids_pairing;
use crate::TermCore;

/// How one Host's connection is doing.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ConnectionState {
    /// Not trying: `connect()` has not been called (or `disconnect()` was).
    Idle,
    /// The socket is up and the Host accepted this phone.
    Connected,
    /// Dialing or between attempts; the last screen stays up, sending is off.
    Reconnecting,
    /// Not reachable and Rails last heard the Mac go to sleep (see
    /// `note_host_asleep`). Still retrying, at the slow end of the backoff.
    Asleep,
    /// Several attempts in a row failed. Still retrying; `Retry` is `reconnect_now`.
    CantReach,
    /// The Host dropped this pairing (or the secret is gone). Not retried;
    /// the app offers Pair again.
    NotPaired,
    /// The Host refused over protocol versions. `host_version` is "major.minor".
    /// Retried slowly (an update on either side fixes it). `update` says which
    /// side has to update (C13).
    VersionNotice { host_version: String, update: crate::version::UpdateSide, reason: String },
}

/// One Host's connection state, for `host_connections()`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostConnection {
    pub host_id: String,
    pub state: ConnectionState,
    /// Unix seconds of the last time this phone was connected, `None` if never.
    pub last_connected: Option<i64>,
    /// Why the last attempt failed (for a "details" line), while not Connected.
    pub detail: Option<String>,
    /// The Host sent a VT re-emit because its snapshot format is newer than the
    /// phone reads (C13): Terminals still show, but JAIT should be updated.
    pub update_jait: bool,
}

/// What a consumer (C6+) sees, per Host, in order.
#[derive(Debug, Clone)]
pub(crate) enum LiveEvent {
    /// A fresh connection is up. Send calls through the handle (or [`Live::call`]).
    /// Everything per-connection (roster resync, attach) restarts here.
    Up(Handle),
    /// A Host event, a call's `Response`, or a `Binary` frame batch. Never
    /// `Connected`/`Failed`/`Refused`/`Disconnected`: those are `Up`/`Down`/state.
    Event(Event),
    /// The connection ended; the handle is dead. A new `Up` follows if it comes back.
    Down,
}

/// Called inline on the connection task, in order: return fast, queue your own work.
pub(crate) type Consumer = Arc<dyn Fn(&str, LiveEvent) + Send + Sync>;
/// What to send in `hello` to resume: per-Terminal last seq and the roster revision.
pub(crate) type ResumeProvider = Arc<dyn Fn(&str) -> (BTreeMap<String, u64>, Option<Revision>) + Send + Sync>;

#[derive(Debug)]
pub(crate) struct NotConnected;

/// Backoff knobs (tests shorten them).
#[derive(Clone)]
pub(crate) struct Tuning {
    pub(crate) initial: Duration,
    pub(crate) max: Duration,
    /// Consecutive failed attempts before Reconnecting becomes Can't reach.
    pub(crate) cant_reach_after: u32,
}

impl Default for Tuning {
    fn default() -> Self {
        Self { initial: Duration::from_secs(1), max: Duration::from_secs(30), cant_reach_after: 3 }
    }
}

struct Shared {
    emitter: Emitter,
    states: Mutex<HashMap<String, (ConnectionState, Option<String>)>>,
    tasks: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
    handles: Mutex<HashMap<String, Handle>>,
    consumers: Mutex<Vec<Consumer>>,
    resume: Mutex<Option<ResumeProvider>>,
    asleep: Mutex<HashSet<String>>,
    tuning: Mutex<Tuning>,
    /// What `hello` says the phone reads (tests change it).
    snapshot_formats: Mutex<Vec<u32>>,
    /// Bumped by `reconnect_now`; each supervisor watches it.
    nudge: watch::Sender<u64>,
    wanted: AtomicBool,
}

impl Shared {
    fn set_state(&self, host_id: &str, state: ConnectionState, detail: Option<String>) {
        let changed = {
            let mut s = self.states.lock().unwrap();
            let new = (state, detail);
            let changed = s.get(host_id).map(|o| o.0 != new.0).unwrap_or(true);
            s.insert(host_id.to_string(), new);
            changed
        };
        if changed {
            self.emitter.emit(vec![TermChange::Connection]);
        }
    }

    fn deliver(&self, host_id: &str, ev: LiveEvent) {
        let consumers = self.consumers.lock().unwrap().clone();
        for c in consumers {
            c(host_id, ev.clone());
        }
    }

    fn down(&self, host_id: &str) {
        if self.handles.lock().unwrap().remove(host_id).is_some() {
            self.deliver(host_id, LiveEvent::Down);
        }
    }
}

pub(crate) struct Live {
    rt: Mutex<Option<tokio::runtime::Runtime>>,
    handle: tokio::runtime::Handle,
    shared: Arc<Shared>,
}

impl Drop for Live {
    fn drop(&mut self) {
        if let Some(rt) = self.rt.lock().unwrap().take() {
            rt.shutdown_background(); // may be dropped from a runtime thread
        }
    }
}

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

impl Live {
    pub(crate) fn new(emitter: Emitter) -> Result<Self, std::io::Error> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("jait-term-live")
            .enable_all()
            .build()?;
        let (nudge, _) = watch::channel(0);
        Ok(Self {
            handle: rt.handle().clone(),
            rt: Mutex::new(Some(rt)),
            shared: Arc::new(Shared {
                emitter,
                states: Default::default(),
                tasks: Default::default(),
                handles: Default::default(),
                consumers: Default::default(),
                resume: Default::default(),
                asleep: Default::default(),
                tuning: Default::default(),
                snapshot_formats: Mutex::new(jait_proto::hello::SNAPSHOT_FORMATS.to_vec()),
                nudge,
                wanted: AtomicBool::new(false),
            }),
        })
    }

    pub(crate) fn wanted(&self) -> bool {
        self.shared.wanted.load(Ordering::SeqCst)
    }

    /// Start a supervisor for each Host in `host_ids` that has none.
    pub(crate) fn start(&self, core: &Arc<TermCore>, host_ids: Vec<String>) {
        self.shared.wanted.store(true, Ordering::SeqCst);
        let mut tasks = self.shared.tasks.lock().unwrap();
        for id in host_ids {
            if tasks.get(&id).map(|t| !t.is_finished()).unwrap_or(false) {
                continue;
            }
            self.shared.set_state(&id, ConnectionState::Reconnecting, None);
            let task = self.handle.spawn(supervise(Arc::downgrade(core), id.clone(), self.shared.clone()));
            tasks.insert(id, task);
        }
    }

    /// Stop one Host's connection (unpair, forget).
    pub(crate) fn stop_host(&self, host_id: &str) {
        if let Some(t) = self.shared.tasks.lock().unwrap().remove(host_id) {
            t.abort();
        }
        self.shared.down(host_id);
        self.shared.states.lock().unwrap().remove(host_id);
        self.shared.emitter.emit(vec![TermChange::Connection]);
    }

    /// Stop every connection; states go back to Idle.
    pub(crate) fn stop_all(&self) {
        self.shared.wanted.store(false, Ordering::SeqCst);
        let tasks: Vec<_> = self.shared.tasks.lock().unwrap().drain().collect();
        for (id, t) in tasks {
            t.abort();
            self.shared.down(&id);
            let mut s = self.shared.states.lock().unwrap();
            if !matches!(s.get(&id), Some((ConnectionState::NotPaired, _))) {
                s.remove(&id);
            }
        }
        self.shared.emitter.emit(vec![TermChange::Connection]);
    }

    pub(crate) fn nudge(&self) {
        self.shared.nudge.send_modify(|n| *n += 1);
    }

    pub(crate) fn state_of(&self, host_id: &str) -> Option<(ConnectionState, Option<String>)> {
        self.shared.states.lock().unwrap().get(host_id).cloned()
    }

    pub(crate) fn note_asleep(&self, host_id: &str, asleep: bool) {
        let mut a = self.shared.asleep.lock().unwrap();
        if asleep { a.insert(host_id.to_string()) } else { a.remove(host_id) };
    }

    /// Receive every [`LiveEvent`] of every Host from now on.
    pub(crate) fn add_consumer(&self, c: Consumer) {
        self.shared.consumers.lock().unwrap().push(c);
    }

    /// Supply the `hello` resume points (C6 roster revision, C8 terminal seqs).
    pub(crate) fn set_resume_provider(&self, p: ResumeProvider) {
        *self.shared.resume.lock().unwrap() = Some(p);
    }

    /// Queue `call` on the Host's current connection; the answer arrives as a
    /// `LiveEvent::Event(Event::Response)` carrying the returned id.
    pub(crate) fn call(&self, host_id: &str, call: Call) -> Result<RequestId, NotConnected> {
        let h = self.shared.handles.lock().unwrap().get(host_id).cloned().ok_or(NotConnected)?;
        Ok(h.call(call))
    }

    pub(crate) fn set_snapshot_formats(&self, formats: Vec<u32>) {
        *self.shared.snapshot_formats.lock().unwrap() = formats;
    }

    pub(crate) fn set_tuning(&self, t: Tuning) {
        *self.shared.tuning.lock().unwrap() = t;
    }
}

enum Attempt {
    /// Connected at some point; the socket then ended (cleanly or not).
    Ended { was_up: bool, detail: String },
    Refused { host: ProtocolVersion, reason: String, code: RefuseCode },
    Failed(String),
    Nudged,
}

async fn supervise(core: Weak<TermCore>, host_id: String, shared: Arc<Shared>) {
    let mut failures: u32 = 0;
    let mut nudged = shared.nudge.subscribe();
    loop {
        // Read what an attempt needs, then let go of the core while awaiting.
        let (endpoint, timeout, secret, resume) = {
            let Some(core) = core.upgrade() else { return };
            let Some(host) = core.hosts.lock().unwrap().find(&host_id) else {
                shared.states.lock().unwrap().remove(&host_id);
                shared.emitter.emit(vec![TermChange::Connection]);
                return;
            };
            if host.not_paired {
                shared.set_state(&host_id, ConnectionState::NotPaired, None);
                return;
            }
            // C4's rule: a missing or unreadable secret voids the pairing.
            let secret = match core.read_secret(&host) {
                Ok(Some(s)) => s,
                Ok(None) => {
                    shared.set_state(&host_id, ConnectionState::NotPaired, None);
                    return;
                }
                Err(e) => {
                    // The store threw: not proof the pairing is gone. Retry.
                    drop(core);
                    failures += 1;
                    backoff(&shared, &host_id, failures, e.to_string(), &mut nudged).await;
                    continue;
                }
            };
            let (endpoint, timeout) = core.endpoint_for(&host);
            let resume = shared.resume.lock().unwrap().clone().map(|p| p(&host_id));
            (endpoint, timeout, secret, resume)
        };

        nudged.borrow_and_update();
        let attempt = tokio::select! {
            a = attempt(&endpoint, timeout, &secret, resume, &host_id, &shared, &core) => a,
            _ = nudged.changed() => Attempt::Nudged,
        };
        shared.down(&host_id);
        match attempt {
            Attempt::Nudged => {
                failures = 0;
                shared.set_state(&host_id, ConnectionState::Reconnecting, None);
            }
            Attempt::Ended { was_up, detail } => {
                // A connection that was up gets an immediate first retry.
                failures = if was_up { 0 } else { failures + 1 };
                if was_up {
                    shared.set_state(&host_id, ConnectionState::Reconnecting, Some(detail));
                } else {
                    backoff(&shared, &host_id, failures, detail, &mut nudged).await;
                }
            }
            Attempt::Failed(detail) => {
                failures += 1;
                backoff(&shared, &host_id, failures, detail, &mut nudged).await;
            }
            Attempt::Refused { host, reason, code } => {
                if voids_pairing(code) {
                    if let Some(core) = core.upgrade() {
                        let host_entry = core.hosts.lock().unwrap().find(&host_id);
                        if let Some(h) = host_entry {
                            let _ = core.mark_void(&h);
                        }
                    }
                    shared.set_state(&host_id, ConnectionState::NotPaired, None);
                    return;
                }
                failures += 1;
                if code == RefuseCode::UnsupportedVersion {
                    let update = crate::version::classify(host, ProtocolVersion::CURRENT);
                    let state = ConnectionState::VersionNotice { host_version: host.to_string(), update, reason: reason.clone() };
                    shared.set_state(&host_id, state, Some(reason));
                    let max = shared.tuning.lock().unwrap().max;
                    wait(max, &mut nudged).await;
                } else {
                    // LoginUnknown, Unavailable and the rest: the Host's side, transient.
                    backoff(&shared, &host_id, failures, reason, &mut nudged).await;
                }
            }
        }
    }
}

/// Set the state for `failures` failed attempts in a row, then wait the backoff
/// (or a nudge).
async fn backoff(shared: &Shared, host_id: &str, failures: u32, detail: String, nudged: &mut watch::Receiver<u64>) {
    let t = shared.tuning.lock().unwrap().clone();
    let asleep = shared.asleep.lock().unwrap().contains(host_id);
    let state = if asleep {
        ConnectionState::Asleep
    } else if failures >= t.cant_reach_after {
        ConnectionState::CantReach
    } else {
        ConnectionState::Reconnecting
    };
    shared.set_state(host_id, state, Some(detail));
    let shift = failures.saturating_sub(1).min(16);
    let delay = t.initial.saturating_mul(1u32 << shift).min(t.max);
    wait(delay, nudged).await;
}

async fn wait(delay: Duration, nudged: &mut watch::Receiver<u64>) {
    tokio::select! {
        _ = tokio::time::sleep(delay) => {}
        _ = nudged.changed() => {}
    }
}

async fn attempt(
    endpoint: &Endpoint,
    connect_timeout: Duration,
    secret: &str,
    resume: Option<(BTreeMap<String, u64>, Option<Revision>)>,
    host_id: &str,
    shared: &Arc<Shared>,
    core: &Weak<TermCore>,
) -> Attempt {
    let ws = match tokio::time::timeout(connect_timeout, handshake::dial(endpoint)).await {
        Err(_) => return Attempt::Failed("timed out".into()),
        Ok(Err(e)) => return Attempt::Failed(e),
        Ok(Ok(ws)) => ws,
    };
    let mut hello = Hello::new(ClientKind::Device);
    hello.device_secret = Some(secret.to_string());
    hello.snapshot_formats = shared.snapshot_formats.lock().unwrap().clone();
    if let Some((seqs, rev)) = resume {
        hello.resume = seqs;
        hello.roster_revision = rev;
    }

    let up = Arc::new(AtomicBool::new(false));
    let mut out = {
        let (shared, host_id, up, core) = (shared.clone(), host_id.to_string(), up.clone(), core.clone());
        Box::pin(futures_util::sink::unfold((), move |(), ev: Event| {
            let (shared, host_id, up, core) = (shared.clone(), host_id.clone(), up.clone(), core.clone());
            async move {
                match ev {
                    Event::Connected(handle) => {
                        up.store(true, Ordering::SeqCst);
                        shared.handles.lock().unwrap().insert(host_id.clone(), handle.clone());
                        if let Some(core) = core.upgrade() {
                            let _ = core.hosts.lock().unwrap().touch_connected(&host_id, now_secs());
                            core.screen.set_host_name(&host_id, handle.device_name().map(str::to_string));
                        }
                        shared.set_state(&host_id, ConnectionState::Connected, None);
                        shared.emitter.emit(vec![TermChange::Hosts]);
                        shared.deliver(&host_id, LiveEvent::Up(handle));
                    }
                    Event::Failed(_) | Event::Refused { .. } | Event::Disconnected => {}
                    other => shared.deliver(&host_id, LiveEvent::Event(other)),
                }
                Ok::<(), std::convert::Infallible>(())
            }
        }))
    };

    // The Host gets `connect_timeout` to answer hello; once up, no limit.
    let answer_limit = {
        let up = up.clone();
        async move {
            tokio::time::sleep(connect_timeout).await;
            if up.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
        }
    };
    let served = tokio::select! {
        r = serve_coded(ws, &hello, &mut out) => r,
        _ = answer_limit => Err("the Host did not answer".to_string()),
    };
    let was_up = up.load(Ordering::SeqCst);
    match served {
        Ok(Served::Closed) => Attempt::Ended { was_up, detail: "the Host closed the connection".into() },
        Ok(Served::Refused { host, reason, code }) => Attempt::Refused { host, reason, code },
        Err(e) if was_up => Attempt::Ended { was_up, detail: e },
        Err(e) => Attempt::Failed(e),
    }
}
