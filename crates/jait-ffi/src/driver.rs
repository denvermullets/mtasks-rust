//! The sync driver: runs the pure `Scheduler` on the core's runtime. It owns no
//! timing logic of its own; it feeds the scheduler events and acts on decisions.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use jait_data::api::ApiClient;
use jait_data::sync::engine::SyncEngine;
use jait_data::sync::scheduler::{CycleKind, Event, Run, Scheduler};
use jait_data::Storage;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::changes::{Emitter, Snapshot};
use crate::session::Session;
use crate::CoreSettings;

/// What the app (or a command) can tell a running driver.
pub(crate) enum Command {
    /// A local write was queued: push it soon.
    LocalWrite,
}

pub(crate) async fn run(
    storage: Storage,
    settings: Arc<Mutex<CoreSettings>>,
    emitter: Emitter,
    session: Session,
    mut commands: UnboundedReceiver<Command>,
) {
    let mut scheduler = Scheduler::new(Instant::now());
    // A startup sync, as the desktop's launch does.
    let mut decision = scheduler.handle(Event::ManualSync, Instant::now());
    loop {
        if let Some(run) = decision.action() {
            let kind = match run {
                Run::Data(kind) => kind,
                Run::Poll => CycleKind::Full, // not scheduled: Scheduler::new has no poll cadence
            };
            let ok = cycle(&storage, &settings, &emitter, &session, kind).await;
            if session.state() == crate::SessionState::SignedOut {
                return; // a 401: sync stops, data and queue stay (ADR 0014)
            }
            decision = scheduler.handle(Event::CycleFinished { success: ok }, Instant::now());
            continue;
        }
        let event = match decision.next_delay {
            Some(delay) => tokio::select! {
                _ = tokio::time::sleep(delay) => Event::Tick,
                cmd = commands.recv() => match cmd {
                    Some(Command::LocalWrite) => Event::LocalWrite,
                    None => return,
                },
            },
            None => match commands.recv().await {
                Some(Command::LocalWrite) => Event::LocalWrite,
                None => return,
            },
        };
        decision = scheduler.handle(event, Instant::now());
    }
}

/// One cycle, with the changes it made reported. Returns whether it succeeded.
async fn cycle(
    storage: &Storage,
    settings: &Mutex<CoreSettings>,
    emitter: &Emitter,
    session: &Session,
    kind: CycleKind,
) -> bool {
    let creds = settings.lock().unwrap().clone();
    let (Some(base), Some(token)) = (creds.base_url, creds.token) else { return false };
    let Ok(client) = ApiClient::new(base, token) else { return false };
    let before = storage.open().map(|c| Snapshot::take(&c)).ok();
    let report = match kind {
        CycleKind::Full => SyncEngine::full_cycle(&client, storage).await,
        CycleKind::PushOnly => SyncEngine::push_cycle(&client, storage).await,
    };
    if let (Some(before), Ok(conn)) = (before, storage.open()) {
        emitter.emit(before.changes_to(&Snapshot::take(&conn)));
    }
    if report.auth_failed() {
        session.token_rejected();
    }
    report.cycle_succeeded()
}
