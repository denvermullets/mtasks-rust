//! C6 (JRAN-164): the roster the phone shows. Each Host's Terminals grouped by
//! the desktop Tab that owns them, as the Host pushes them (ADRs 0016, 0023).
//!
//! State per Host lives in [`RosterStore`], fed by a [`Live`](crate::live)
//! consumer: `jait_host_client::roster::HostRoster` holds the Terminals (full
//! copy, deltas by revision, gap = refetch), the Tab list comes from
//! `Event::Tabs` and `Call::ListTabs` (asked on every fresh connection).
//! Nothing polls: a change emits `TermChange::Roster`, Kotlin re-reads
//! `roster()`.

use std::collections::HashMap;
use std::sync::Mutex;

use jait_host_client::connection::{Event, Handle};
use jait_host_client::holder;
use jait_host_client::roster::{Applied, HostRoster};
use jait_proto::control::{
    Call, ClientKind, EndedReason, Event as HostEvent, NeedKind, Outcome, RequestId, RosterEntry, RosterResult, TabInfo,
    TabsResult, TerminalState,
};

use crate::changes::{Emitter, TermChange};
use crate::live::LiveEvent;

/// A Terminal's state, as the row shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TermState {
    NeedsYou,
    Working,
    Idle,
    Stopped,
}

/// Why a Stopped Terminal is stopped (C14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum StoppedHow {
    /// Its program ended by itself; the last screen is kept until it is started again.
    Exited,
    /// The Host crashed while it was Open.
    HostCrashed,
    /// Restored as Stopped (never started since the Host started, or stopped by the person):
    /// attaching starts it.
    Restored,
}

/// What a Terminal waits on the person for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TermNeed {
    Blocked,
    Error,
    Done,
    Notified,
    Bell,
    /// A kind a newer Host sent.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum HolderKind {
    Desktop,
    Device,
}

/// Who last typed into a Terminal (the Input holder, ADR 0011).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TermHolder {
    pub kind: HolderKind,
    /// A paired device's display name; `None` for the desktop.
    pub device_name: Option<String>,
    /// "On Pixel" when a device holds it (the desktop holding it is the normal
    /// case and has no badge). Same text the desktop shows.
    pub badge: Option<String>,
}

/// One Terminal row.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TerminalRow {
    pub terminal_id: String,
    pub name: String,
    pub state: TermState,
    /// Something is running in the foreground (closing asks first).
    pub busy: bool,
    /// Foreground program ("claude", "zsh"), if the Host reported one.
    pub program: Option<String>,
    /// The program is Claude Code.
    pub claude: bool,
    /// The program's own status title, if any.
    pub title: Option<String>,
    pub branch: Option<String>,
    pub input_holder: Option<TermHolder>,
    pub need: Option<TermNeed>,
    /// Set only while `state` is Stopped.
    pub stopped: Option<StoppedHow>,
    /// 0-based place among its Tab's Terminals (rows arrive sorted by it).
    pub position: u32,
}

/// One desktop Tab and its Terminals.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TabGroup {
    pub tab_id: String,
    pub name: String,
    pub terminals: Vec<TerminalRow>,
}

/// One Host's roster.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostRosterView {
    pub host_id: String,
    /// False until the Host has a Tab list (the desktop never sent one): the
    /// app disables the plus, since a Terminal is started in an existing Tab.
    pub has_tabs: bool,
    /// A roster has arrived at least once (so an empty `tabs` means empty, not unknown).
    pub loaded: bool,
    /// Tabs in desktop order. Terminals whose Tab is not listed are left out
    /// and come back if the Tab does.
    pub tabs: Vec<TabGroup>,
}

fn row(e: &RosterEntry) -> TerminalRow {
    let side = e.sidebar.as_ref();
    let some = |s: Option<&str>| s.filter(|s| !s.is_empty()).map(str::to_string);
    TerminalRow {
        terminal_id: e.terminal_id.clone(),
        name: e.name.clone(),
        state: match e.state {
            TerminalState::NeedsYou => TermState::NeedsYou,
            TerminalState::Working => TermState::Working,
            TerminalState::Stopped => TermState::Stopped,
            TerminalState::Idle | TerminalState::Unknown => TermState::Idle,
        },
        busy: e.busy,
        program: some(side.map(|s| s.program.as_str())),
        claude: side.map(|s| s.claude).unwrap_or(false),
        title: some(side.map(|s| s.title.as_str())),
        branch: some(side.and_then(|s| s.branch.as_deref())),
        input_holder: e.input_holder.as_ref().map(|h| TermHolder {
            kind: match h.kind {
                ClientKind::Desktop => HolderKind::Desktop,
                ClientKind::Device => HolderKind::Device,
            },
            device_name: h.device_name.clone(),
            badge: holder::badge(e),
        }),
        need: e.need.map(|n| match n {
            NeedKind::Blocked => TermNeed::Blocked,
            NeedKind::Error => TermNeed::Error,
            NeedKind::Done => TermNeed::Done,
            NeedKind::Notified => TermNeed::Notified,
            NeedKind::Bell => TermNeed::Bell,
            NeedKind::Unknown => TermNeed::Other,
        }),
        stopped: (e.state == TerminalState::Stopped).then(|| match e.ended {
            Some(EndedReason::Exited) => StoppedHow::Exited,
            Some(EndedReason::HostCrashed) => StoppedHow::HostCrashed,
            _ => StoppedHow::Restored,
        }),
        position: e.position,
    }
}

#[derive(Debug)]
enum Pending {
    Roster,
    Tabs,
}

#[derive(Default)]
struct HostState {
    roster: HostRoster,
    tabs: Vec<TabInfo>,
    /// The Host has told us its Tab list (even an empty one pushed by the
    /// desktop) or has one now.
    has_tabs: bool,
    handle: Option<Handle>,
    pending: HashMap<RequestId, Pending>,
}

impl HostState {
    fn view(&self, host_id: &str) -> HostRosterView {
        let tabs = self
            .tabs
            .iter()
            .map(|t| TabGroup {
                tab_id: t.id.clone(),
                name: t.name.clone(),
                terminals: self.roster.for_tab(&t.id).map(row).collect(),
            })
            .collect();
        HostRosterView { host_id: host_id.to_string(), has_tabs: self.has_tabs, loaded: self.roster.is_loaded(), tabs }
    }

    fn ask(&mut self, call: Call, what: Pending) {
        if let Some(h) = &self.handle {
            let id = h.call(call);
            self.pending.insert(id, what);
        }
    }

    fn set_tabs(&mut self, tabs: Vec<TabInfo>, pushed: bool) -> bool {
        let had = self.has_tabs;
        self.has_tabs |= pushed || !tabs.is_empty();
        let changed = self.tabs != tabs || had != self.has_tabs;
        self.tabs = tabs;
        changed
    }

    fn apply(&mut self, a: Applied) -> bool {
        match a {
            Applied::Changed => true,
            Applied::Unchanged => false,
            Applied::Gap => {
                self.ask(Call::List, Pending::Roster);
                false
            }
        }
    }
}

pub(crate) struct RosterStore {
    hosts: Mutex<HashMap<String, HostState>>,
    emitter: Emitter,
}

impl RosterStore {
    pub(crate) fn new(emitter: Emitter) -> Self {
        Self { hosts: Default::default(), emitter }
    }

    pub(crate) fn view(&self, host_id: &str) -> Option<HostRosterView> {
        self.hosts.lock().unwrap().get(host_id).map(|s| s.view(host_id))
    }

    /// The foreground program the Host last reported for a Terminal (C17: the Busy confirm names it).
    pub(crate) fn program(&self, host_id: &str, terminal_id: &str) -> Option<String> {
        let hosts = self.hosts.lock().unwrap();
        row(hosts.get(host_id)?.roster.get(terminal_id)?).program
    }

    /// The revision to put in `hello`, when a roster is held.
    pub(crate) fn revision(&self, host_id: &str) -> Option<u64> {
        self.hosts.lock().unwrap().get(host_id).filter(|s| s.roster.is_loaded()).map(|s| s.roster.revision())
    }

    /// Who holds input on a Terminal, as the roster last said (C7's grid).
    pub(crate) fn input_holder(&self, host_id: &str, terminal_id: &str) -> Option<jait_proto::control::InputHolder> {
        self.hosts.lock().unwrap().get(host_id)?.roster.get(terminal_id)?.input_holder.clone()
    }

    /// Unpair or forget: drop everything held for the Host.
    pub(crate) fn forget(&self, host_id: &str) {
        if self.hosts.lock().unwrap().remove(host_id).is_some() {
            self.emitter.emit(vec![TermChange::Roster]);
        }
    }

    /// The `Live` consumer. Runs inline on the connection task: no blocking.
    pub(crate) fn on_live(&self, host_id: &str, ev: LiveEvent) {
        let mut hosts = self.hosts.lock().unwrap();
        let st = hosts.entry(host_id.to_string()).or_default();
        let changed = match ev {
            LiveEvent::Up(handle) => {
                st.handle = Some(handle);
                st.pending.clear();
                // The Host sends the full roster itself right after hello.
                st.ask(Call::ListTabs, Pending::Tabs);
                false
            }
            LiveEvent::Down => {
                st.handle = None;
                st.pending.clear();
                // Keep showing the last roster until the next full one.
                st.roster.mark_stale();
                false
            }
            LiveEvent::Event(Event::Host(h)) => match h {
                HostEvent::RosterFull { revision, terminals } => {
                    let a = st.roster.apply_full(revision, terminals);
                    st.apply(a)
                }
                HostEvent::RosterDelta { revision, upserted, removed } => {
                    let a = st.roster.apply_delta(revision, upserted, &removed);
                    st.apply(a)
                }
                HostEvent::Tabs { tabs } => st.set_tabs(tabs, true),
                _ => false,
            },
            LiveEvent::Event(Event::Response(r)) => match st.pending.remove(&r.id) {
                Some(Pending::Roster) => match r.result_as::<RosterResult>() {
                    Some(res) => {
                        let a = st.roster.apply_result(res);
                        st.apply(a)
                    }
                    None => false,
                },
                Some(Pending::Tabs) if matches!(r.outcome, Outcome::Ok(_)) => match r.result_as::<TabsResult>() {
                    Some(res) => st.set_tabs(res.tabs, false),
                    None => false,
                },
                _ => false,
            },
            LiveEvent::Event(_) => false,
        };
        drop(hosts);
        if changed {
            self.emitter.emit(vec![TermChange::Roster]);
        }
    }
}
