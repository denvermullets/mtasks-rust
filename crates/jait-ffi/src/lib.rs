//! The tracker core for mobile apps (ADR 0013): one object, [`JaitCore`], that
//! Kotlin (and later Swift) holds for the life of the app.
//!
//! This is the shared FFI surface and it grows screen by screen (ADR 0017).
//! Today: open at a path, take the Rails base URL and token, `start_sync` /
//! `stop_sync`, and the change-event callback. The first query, `team_list`, is here; more
//! arrive in later tickets on this same object.

use std::path::Path;
use std::sync::{Arc, Mutex};

use jait_data::api::{ApiClient, ApiError};
use jait_data::Storage;

#[cfg(target_os = "android")]
mod android;
mod attachments;
mod activity;
mod board;
mod changes;
mod dashboard;
mod dashboard_edit;
mod dependencies;
mod home;
mod hosts;
mod drawer;
mod driver;
mod hierarchy;
mod links;
mod live;
mod live_notices;
mod lookup;
mod members;
mod moves;
mod project;
mod project_edit;
mod needs_you;
mod notice;
mod projects;
mod recurring;
mod inbox;
mod issue;
mod project_dependencies;
mod jump;
mod issue_edit;
mod labels;
mod issue_commands;
mod session;
mod suggest;
mod theme;

pub use drawer::{DrawerDashboard, DrawerProject, DrawerSection, DrawerSectionKind, DrawerTeam, DrawerTree};
pub use board::{Board, BoardCard, BoardCardLabel, BoardGroup, GroupIcon};
pub use issue::{
    IssueAssignee, IssueDue, IssueEstimate, IssueLabel, IssueLane, IssueLatestEvent, IssueParent, IssuePriority,
    IssueProject, IssueRelations, IssueScreen,
};
pub use attachments::{AttachOutcome, AttachmentItem, AttachmentKind, InlineImageOutcome, UploadStatus};
pub use activity::{ActivityEntry, ActivityEntryKind, ActivityFilter};
pub use dashboard::{DashboardFilter, DashboardScreenGroup, DashboardOptions, DashboardRow, DashboardScreen, DashboardSort};
pub use home::HomePage;
pub use dashboard_edit::{
    DashboardEditOutcome, DashboardGroupDetail, DashboardGroupInput, DashboardGroupMove, DashboardSource,
    DashboardSourceInput, DashboardSourceKind, DashboardSourceOption,
};
pub use dependencies::{ChainLevel, ChainRelated, ChainRow, DependencyChain, RelatedKind};
pub use project_dependencies::{ProjectDependencyMap, RankRow, RankSection};
pub use changes::{ChangeListener, EntityChange, EntityKind};
pub use jump::{JumpKind, JumpResult};
pub use issue_edit::{
    EstimateOption, IssueOptions, LabelOption, LaneOption, MemberOption, PriorityOption, ProjectOption,
};
pub use labels::LabelSearch;
pub use hosts::{RailsHost, RailsHostStatus, RailsTerminal, RailsTerminalState};
pub use issue_commands::{CreateOutcome, DeleteOutcome, NewIssue};
pub use hierarchy::{HierarchyRow, HierarchyScreen};
pub use links::{LinkKind, LinkOutcome};
pub use lookup::{IssueSummary, MemberSummary};
pub use moves::{MoveGrouping, MoveOption, MoveOutcome};
pub use project_edit::{ProjectFieldOption, ProjectPriorityChoice, ProjectStatusChoice};
pub use project::{BurndownPoint, ProgressNumbers, ProjectDate, ProjectLead, ProjectScreen};
pub use recurring::{RecurringFormErrors, RecurringInput, RecurringIssueItem, RecurringLabel, RecurringSaveOutcome};
pub use live::{LiveListener, LiveState};
pub use live_notices::NoticeListener;
pub use needs_you::{NeedsYouDecision, NeedsYouNotice, NeedsYouRef, NEEDS_YOU_HEADLINE};
pub use notice::NotificationPoll;
pub use session::{SessionListener, SessionState, SignInOutcome};

uniffi::setup_scaffolding!();

/// The Android-only migration list (numbers 2000+, ADR 0017). Empty until the
/// phone needs a table of its own; a fresh phone runs only the shared list.
const ANDROID_MIGRATIONS: &[jait_data::db::migrations::Migration] = &[session::MIGRATION_2000, notice::MIGRATION_2001, session::MIGRATION_2002];

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum CoreError {
    /// The database or the Files root could not be opened or migrated.
    #[error("storage: {0}")]
    Storage(String),
    /// The Rails base URL was blank or not an http(s) URL.
    #[error("invalid base URL: {0}")]
    InvalidBaseUrl(String),
    /// The token was blank.
    #[error("missing token")]
    MissingToken,
    /// The runtime or HTTP client could not be built.
    #[error("setup: {0}")]
    Setup(String),
    /// The server rejected the token (401).
    #[error("unauthorized")]
    Unauthorized,
    /// The server could not be reached or answered badly.
    #[error("network: {0}")]
    Network(String),
    /// The server is throttling pairing-code attempts (429): wait, then retry.
    #[error("rate limited")]
    RateLimited,
    /// Sync was asked to start while the session is `SignedOut`: sign in first.
    #[error("signed out")]
    SignedOut,
}

/// What the core currently knows about the server. `None` until set.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreSettings {
    pub base_url: Option<String>,
    pub token: Option<String>,
}

/// One row of the team list screen.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TeamListItem {
    /// The local row id (what change events carry).
    pub id: String,
    /// The team's short key, e.g. "COR".
    pub key: String,
    pub name: String,
    /// "owner", "admin" or "member"; `None` before a pull carried it.
    pub role: Option<String>,
    pub archived: bool,
}

/// The one object the app holds. It owns the tokio runtime that every later
/// async call, sync cycle and callback runs on.
#[derive(uniffi::Object)]
pub struct JaitCore {
    storage: Storage,
    runtime: tokio::runtime::Runtime,
    settings: Arc<Mutex<CoreSettings>>,
    listener: changes::ListenerSlot,
    emitter: changes::Emitter,
    sync: Mutex<Option<Running>>,
    session: session::Session,
    live: live::Live,
    rails_hosts: Arc<hosts::HostsCache>,
}

/// A started sync: the driver task and the way to nudge it.
struct Running {
    task: tokio::task::JoinHandle<()>,
    commands: tokio::sync::mpsc::UnboundedSender<driver::Command>,
}

#[uniffi::export]
impl JaitCore {
    /// Open the core on the database at `db_path` (created and migrated with the
    /// shared migrations plus the Android list). `files_root` is where the file
    /// cache and upload outbox live. Both come from the app (Android's files dir);
    /// the core never looks a path up.
    #[uniffi::constructor]
    pub fn new(db_path: String, files_root: String) -> Result<Arc<Self>, CoreError> {
        let storage = Storage::new(&db_path, &files_root, ANDROID_MIGRATIONS);
        for dir in [Path::new(&files_root), Path::new(&db_path).parent().unwrap_or(Path::new("."))] {
            std::fs::create_dir_all(dir).map_err(|e| CoreError::Storage(e.to_string()))?;
        }
        storage.open().map_err(|e| CoreError::Storage(e.to_string()))?;
        // Callback and sync work all run on these threads; Kotlin must hop off
        // them before touching UI (device spike C1: the callback thread is a
        // JNA-attached native thread, never the main thread).
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("jait-tokio")
            .enable_all()
            .build()
            .map_err(|e| CoreError::Setup(e.to_string()))?;
        let listener: changes::ListenerSlot = Arc::new(Mutex::new(None));
        let emitter = changes::start_dispatcher(listener.clone()).map_err(|e| CoreError::Setup(e.to_string()))?;
        Ok(Arc::new(Self {
            storage,
            runtime,
            settings: Arc::new(Mutex::new(CoreSettings { base_url: None, token: None })),
            listener,
            emitter,
            sync: Mutex::new(None),
            session: session::Session::new(),
            live: live::Live::new(),
            rails_hosts: Arc::default(),
        }))
    }

    /// Set the Rails base URL and the API token (the app keeps the token in the
    /// Keystore and hands it over each launch; the core holds it in memory only).
    pub fn set_credentials(&self, base_url: String, token: String) -> Result<(), CoreError> {
        let (base_url, token) = normalise_credentials(base_url, token)?;
        *self.settings.lock().unwrap() = CoreSettings { base_url: Some(base_url), token: Some(token) };
        Ok(())
    }

    /// The current settings, as last set.
    pub fn settings(&self) -> CoreSettings {
        self.settings.lock().unwrap().clone()
    }

    /// Register (or, with `None`, remove) the one change-event listener. It hears
    /// about local writes and about what each sync cycle pulled. See
    /// [`ChangeListener`] for the thread it is called on.
    pub fn set_change_listener(&self, listener: Option<Arc<dyn ChangeListener>>) {
        *self.listener.lock().unwrap() = listener;
    }

    /// Start syncing in the background: one cycle now, then on the scheduler's
    /// cadence (60 s focused, backing off on failure), plus a push after each
    /// local write. Idempotent while running. Needs credentials first. Call from
    /// app foreground and from the WorkManager job; pair with [`stop_sync`].
    /// Credentials changed while running are picked up by the next cycle.
    ///
    /// [`stop_sync`]: JaitCore::stop_sync
    pub fn start_sync(&self) -> Result<(), CoreError> {
        if self.session.state() == session::SessionState::SignedOut {
            return Err(CoreError::SignedOut);
        }
        let mut running = self.sync.lock().unwrap();
        // A driver that ended on its own (a 401) is not running.
        if running.as_ref().is_some_and(|r| !r.task.is_finished()) {
            return Ok(());
        }
        {
            let s = self.settings.lock().unwrap();
            if s.base_url.is_none() || s.token.is_none() {
                return Err(CoreError::MissingToken);
            }
        }
        let (commands, rx) = tokio::sync::mpsc::unbounded_channel();
        // The task holds clones of storage, settings and the emitter, never
        // `Arc<JaitCore>`: the last drop must not land on a runtime thread.
        let task = self.runtime.spawn(driver::run(
            self.storage.clone(),
            self.settings.clone(),
            self.emitter.clone(),
            self.session.clone(),
            rx,
        ));
        *running = Some(Running { task, commands });
        Ok(())
    }

    /// Stop syncing: no further cycles start, and the one in flight is dropped at
    /// its next await point (its transactions roll back; queued edits stay
    /// queued). Returns without waiting. Change events already queued may still
    /// arrive shortly after. A no-op when not running; `start_sync` may follow.
    pub fn stop_sync(&self) {
        if let Some(r) = self.sync.lock().unwrap().take() {
            r.task.abort();
        }
    }

    /// Whether `start_sync` is in effect.
    pub fn is_syncing(&self) -> bool {
        self.sync.lock().unwrap().as_ref().is_some_and(|r| !r.task.is_finished())
    }

    /// The team list screen: every team the phone knows, ready to show. Active
    /// teams first, then archived ones (Rails stopped returning them), each group
    /// by name ignoring case. Empty before the first sync. Re-run it when a
    /// change event names `EntityKind::Team`.
    pub fn team_list(&self) -> Result<Vec<TeamListItem>, CoreError> {
        let conn = self.storage.open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let mut teams = jait_data::db::queries::all_teams(&conn).map_err(|e| CoreError::Storage(e.to_string()))?;
        teams.sort_by_cached_key(|t| (t.archived_at.is_some(), t.name.to_lowercase(), t.identifier.clone()));
        Ok(teams
            .into_iter()
            .map(|t| TeamListItem {
                archived: t.archived_at.is_some(),
                id: t.id,
                key: t.identifier,
                name: t.name,
                role: t.role,
            })
            .collect())
    }

    /// The team's Rails id (what `/teams/<id>/edit` web links use); `None` for
    /// an unknown team or one Rails has not confirmed yet.
    pub fn team_remote_id(&self, team_id: String) -> Result<Option<i64>, CoreError> {
        let conn = self.storage.open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let teams = jait_data::db::queries::all_teams(&conn).map_err(|e| CoreError::Storage(e.to_string()))?;
        Ok(teams.into_iter().find(|t| t.id == team_id).and_then(|t| t.remote_id))
    }
}

// Helpers for the command tickets (`local_write` is not used until the first command).
#[allow(dead_code)]
impl JaitCore {
    /// The shape every local command follows: write through `f` (which should
    /// enqueue its `sync_queue` entry), tell the listener what changed, and only
    /// then let a running sync push it.
    pub(crate) fn local_write<T>(
        &self,
        changes: Vec<EntityChange>,
        f: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T>,
    ) -> Result<T, CoreError> {
        let conn = self.storage.open().map_err(|e| CoreError::Storage(e.to_string()))?;
        let out = f(&conn).map_err(|e| CoreError::Storage(e.to_string()))?;
        self.emitter.emit(changes);
        if let Some(r) = self.sync.lock().unwrap().as_ref() {
            let _ = r.commands.send(driver::Command::LocalWrite);
        }
        Ok(out)
    }

    /// Like [`local_write`](Self::local_write) for commands that may refuse or
    /// find nothing to change: `f` returns the changes to announce, or `None`
    /// when it wrote nothing (no event, no push nudge).
    pub(crate) fn local_command(
        &self,
        f: impl FnOnce(&rusqlite::Connection) -> Result<Option<Vec<EntityChange>>, CoreError>,
    ) -> Result<(), CoreError> {
        let conn = self.storage.open().map_err(|e| CoreError::Storage(e.to_string()))?;
        if let Some(changes) = f(&conn)? {
            self.emitter.emit(changes);
            if let Some(r) = self.sync.lock().unwrap().as_ref() {
                let _ = r.commands.send(driver::Command::LocalWrite);
            }
        }
        Ok(())
    }

    /// Tell the listener about a change whose ids are only known after the write.
    pub(crate) fn announce(&self, changes: Vec<EntityChange>) {
        self.emitter.emit(changes);
    }

    pub(crate) fn storage(&self) -> &Storage {
        &self.storage
    }

    pub(crate) fn runtime(&self) -> &tokio::runtime::Runtime {
        &self.runtime
    }

    /// A client for the current credentials, or `None` before they are set.
    pub(crate) fn client(&self) -> Option<Result<ApiClient, ApiError>> {
        let s = self.settings.lock().unwrap().clone();
        Some(ApiClient::new(s.base_url?, s.token?))
    }
}

/// Trim and check a base URL and token (shared by `set_credentials` and `sign_in`).
pub(crate) fn normalise_credentials(base_url: String, token: String) -> Result<(String, String), CoreError> {
    let base_url = base_url.trim().trim_end_matches('/').to_string();
    if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
        return Err(CoreError::InvalidBaseUrl(base_url));
    }
    let token = token.trim().to_string();
    if token.is_empty() {
        return Err(CoreError::MissingToken);
    }
    Ok((base_url, token))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_data::fake_rails::FakeRails;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::time::Duration;

    struct Recorder(Mutex<Sender<(Option<String>, Vec<EntityChange>)>>);
    impl ChangeListener for Recorder {
        fn on_changes(&self, changes: Vec<EntityChange>) {
            let thread = std::thread::current().name().map(String::from);
            let _ = self.0.lock().unwrap().send((thread, changes));
        }
    }

    pub(crate) fn listen(core: &JaitCore) -> Receiver<(Option<String>, Vec<EntityChange>)> {
        let (tx, rx) = channel();
        core.set_change_listener(Some(Arc::new(Recorder(Mutex::new(tx)))));
        rx
    }

    pub(crate) fn rails_with_team() -> FakeRails {
        let rails = FakeRails::start();
        rails.json(
            "GET",
            "/api/v1/teams",
            serde_json::json!([{"id": 5, "name": "Core", "identifier": "COR", "role": "owner"}]),
        );
        rails
    }

    pub(crate) fn core_for(rails: &FakeRails, tag: &str) -> Arc<JaitCore> {
        let core = open(&tempdir(tag));
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        core
    }

    // Failure bound only: every wait returns the moment its event or condition arrives. A full
    // pull is ~45 serial requests, so on an oversubscribed machine 10s was too tight.
    pub(crate) const WAIT: Duration = Duration::from_secs(60);

    fn team_change() -> Vec<EntityChange> {
        vec![EntityChange { kind: EntityKind::Team, ids: vec!["t-local".into()] }]
    }

    fn insert_team(c: &rusqlite::Connection) -> rusqlite::Result<()> {
        c.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES ('t-local','Local','LOC','2026-01-01','2026-01-01')",
            [],
        )?;
        jait_data::db::sync_queue::enqueue(c, "team", "t-local", "create", None)
    }

    fn tempdir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("jait-ffi-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn open(dir: &Path) -> Arc<JaitCore> {
        JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap()
    }

    #[test]
    fn opening_the_core_creates_and_migrates_the_database_at_the_given_path() {
        let dir = tempdir("open");
        let _core = open(&dir);
        assert!(dir.join("jait.db").exists());
    }

    #[test]
    fn opening_creates_missing_parent_directories() {
        let dir = tempdir("nested");
        let core = JaitCore::new(
            dir.join("a/b/jait.db").to_string_lossy().into(),
            dir.join("c/files").to_string_lossy().into(),
        );
        assert!(core.is_ok());
        assert!(dir.join("a/b/jait.db").exists());
    }

    #[test]
    fn a_path_that_cannot_hold_a_database_is_an_error_not_a_panic() {
        let dir = tempdir("bad");
        std::fs::write(dir.join("file"), b"x").unwrap();
        let r = JaitCore::new(dir.join("file/jait.db").to_string_lossy().into(), dir.join("f").to_string_lossy().into());
        assert!(matches!(r, Err(CoreError::Storage(_))));
    }

    #[test]
    fn settings_start_empty_then_read_back_what_was_set() {
        let core = open(&tempdir("settings"));
        assert_eq!(core.settings(), CoreSettings { base_url: None, token: None });
        core.set_credentials("https://jait.example.com/".into(), " tok-123 ".into()).unwrap();
        assert_eq!(
            core.settings(),
            CoreSettings { base_url: Some("https://jait.example.com".into()), token: Some("tok-123".into()) }
        );
    }

    #[test]
    fn bad_credentials_are_refused_and_leave_the_old_ones() {
        let core = open(&tempdir("refuse"));
        core.set_credentials("https://a.example".into(), "t".into()).unwrap();
        assert!(matches!(core.set_credentials("not a url".into(), "t".into()), Err(CoreError::InvalidBaseUrl(_))));
        assert!(matches!(core.set_credentials("https://b.example".into(), "  ".into()), Err(CoreError::MissingToken)));
        assert_eq!(core.settings().base_url.as_deref(), Some("https://a.example"));
    }

    #[test]
    fn the_credentials_it_was_given_reach_the_server() {
        let rails = FakeRails::start();
        let core = open(&tempdir("reach"));
        assert!(core.client().is_none());
        core.set_credentials(rails.base_url().to_string(), "tok-abc".into()).unwrap();
        let client = core.client().unwrap().unwrap();
        // The core's own runtime drives the request.
        core.runtime().block_on(async { jait_data::api::users::me(&client).await.unwrap() });
        assert_eq!(rails.requests_to("GET", "/api/v1/me").len(), 1);
    }

    #[test]
    fn the_runtime_threads_are_named_for_the_callback_documentation() {
        let core = open(&tempdir("thread"));
        let name = core.runtime().block_on(async {
            tokio::spawn(async { std::thread::current().name().map(String::from) }).await.unwrap()
        });
        assert_eq!(name.as_deref(), Some("jait-tokio"));
    }

    #[test]
    fn after_start_sync_the_pulled_teams_are_reported_as_changed() {
        let rails = rails_with_team();
        let core = core_for(&rails, "pull");
        let events = listen(&core);
        core.start_sync().unwrap();
        let (_, changes) = events.recv_timeout(WAIT).expect("a change event");
        let teams: Vec<_> = changes.iter().filter(|c| c.kind == EntityKind::Team).collect();
        assert_eq!(teams.len(), 1);
        assert_eq!(teams[0].ids.len(), 1);
        let conn = core.storage().open().unwrap();
        let local_ids: Vec<String> = jait_data::db::queries::all_teams(&conn).unwrap().into_iter().map(|t| t.id).collect();
        assert_eq!(teams[0].ids, local_ids);
        core.stop_sync();
    }

    fn rails_with_teams(teams: serde_json::Value) -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", teams);
        rails
    }

    #[test]
    fn the_team_list_is_empty_before_any_sync() {
        let core = open(&tempdir("tl-empty"));
        assert!(core.team_list().unwrap().is_empty());
    }

    #[test]
    fn synced_teams_are_listed_in_order_and_a_team_added_on_the_next_pull_fires_a_change() {
        let rails = rails_with_teams(serde_json::json!([
            {"id": 9, "name": "zeta", "identifier": "ZET", "role": "member"},
            {"id": 5, "name": "Core", "identifier": "COR", "role": "owner"},
            {"id": 7, "name": "alpha", "identifier": "ALP", "role": "admin"},
        ]));
        let core = core_for(&rails, "tl-order");
        let events = listen(&core);
        core.start_sync().unwrap();
        let (_, changes) = events.recv_timeout(WAIT).expect("a change event");
        assert!(changes.iter().any(|c| c.kind == EntityKind::Team));
        let list = core.team_list().unwrap();
        // Names compare case-insensitively.
        assert_eq!(list.iter().map(|t| t.key.as_str()).collect::<Vec<_>>(), ["ALP", "COR", "ZET"]);
        assert_eq!(list[1].name, "Core");
        assert_eq!(list[1].role.as_deref(), Some("owner"));
        assert!(list.iter().all(|t| !t.archived));
        // The ids in the event are the ids the list returns.
        let mut listed: Vec<String> = list.iter().map(|t| t.id.clone()).collect();
        listed.sort();
        assert_eq!(changes.iter().find(|c| c.kind == EntityKind::Team).unwrap().ids, listed);

        // A team appears on Rails; the next cycle pulls it and says so.
        core.stop_sync();
        while events.try_recv().is_ok() {}
        rails.json("GET", "/api/v1/teams", serde_json::json!([
            {"id": 9, "name": "zeta", "identifier": "ZET", "role": "member"},
            {"id": 5, "name": "Core", "identifier": "COR", "role": "owner"},
            {"id": 7, "name": "alpha", "identifier": "ALP", "role": "admin"},
            {"id": 11, "name": "Beta", "identifier": "BET", "role": "member"},
        ]));
        core.start_sync().unwrap();
        let (_, changes) = events.recv_timeout(WAIT).expect("a change event for the new team");
        let after = core.team_list().unwrap();
        assert_eq!(after.iter().map(|t| t.key.as_str()).collect::<Vec<_>>(), ["ALP", "BET", "COR", "ZET"]);
        let beta = after.iter().find(|t| t.key == "BET").unwrap();
        assert!(changes.iter().find(|c| c.kind == EntityKind::Team).unwrap().ids.contains(&beta.id));
        core.stop_sync();
    }

    #[test]
    fn archived_teams_are_flagged_and_sort_after_the_active_ones() {
        let rails = rails_with_teams(serde_json::json!([
            {"id": 5, "name": "Core", "identifier": "COR", "role": "owner"},
            {"id": 7, "name": "Alpha", "identifier": "ALP", "role": "owner"},
        ]));
        let core = core_for(&rails, "tl-archived");
        let events = listen(&core);
        core.start_sync().unwrap();
        events.recv_timeout(WAIT).unwrap();
        core.stop_sync();
        // An archived team is one whose token stopped listing it; stand it in directly.
        core.storage().open().unwrap().execute("UPDATE teams SET archived_at = '2026-12-01' WHERE identifier = 'ALP'", []).unwrap();
        let list = core.team_list().unwrap();
        assert_eq!(list.iter().map(|t| (t.key.as_str(), t.archived)).collect::<Vec<_>>(), [("COR", false), ("ALP", true)]);
    }

    #[test]
    fn callbacks_arrive_on_the_documented_thread() {
        let rails = rails_with_team();
        let core = core_for(&rails, "thread-cb");
        let events = listen(&core);
        core.start_sync().unwrap();
        let (thread, _) = events.recv_timeout(WAIT).unwrap();
        assert_eq!(thread.as_deref(), Some("jait-events"));
        core.stop_sync();
    }

    #[test]
    fn after_stop_sync_no_more_cycles_run() {
        let rails = rails_with_team();
        let core = core_for(&rails, "stop");
        let events = listen(&core);
        core.start_sync().unwrap();
        events.recv_timeout(WAIT).unwrap();
        assert!(core.is_syncing());
        core.stop_sync();
        assert!(!core.is_syncing());
        std::thread::sleep(Duration::from_millis(200));
        let seen = rails.requests().len();
        // A local write would make a running sync push at once.
        core.local_write(team_change(), insert_team).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(rails.requests().len(), seen);
    }

    #[test]
    fn sync_can_be_started_again_after_it_was_stopped() {
        let rails = rails_with_team();
        let core = core_for(&rails, "restart");
        let events = listen(&core);
        core.start_sync().unwrap();
        events.recv_timeout(WAIT).unwrap();
        core.stop_sync();
        std::thread::sleep(Duration::from_millis(200));
        let before = rails.requests_to("GET", "/api/v1/me").len();
        core.start_sync().unwrap();
        let deadline = std::time::Instant::now() + WAIT;
        while rails.requests_to("GET", "/api/v1/me").len() == before {
            assert!(std::time::Instant::now() < deadline, "no second cycle");
            std::thread::sleep(Duration::from_millis(20));
        }
        core.stop_sync();
    }

    #[test]
    fn starting_twice_runs_one_cycle_not_two() {
        let rails = rails_with_team();
        let core = core_for(&rails, "twice");
        let events = listen(&core);
        core.start_sync().unwrap();
        core.start_sync().unwrap();
        events.recv_timeout(WAIT).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(rails.requests_to("GET", "/api/v1/me").len(), 1);
        core.stop_sync();
    }

    #[test]
    fn start_sync_without_credentials_is_refused() {
        let core = open(&tempdir("nocreds"));
        assert!(matches!(core.start_sync(), Err(CoreError::MissingToken)));
        assert!(!core.is_syncing());
    }

    #[test]
    fn a_local_command_reports_its_change_before_anything_is_pushed() {
        let rails = rails_with_team();
        let core = core_for(&rails, "local");
        let events = listen(&core);
        core.local_write(team_change(), insert_team).unwrap();
        let (_, changes) = events.recv_timeout(WAIT).expect("event for the local write");
        assert_eq!(changes, team_change());
        assert!(rails.requests().is_empty(), "nothing pushed yet");
    }

    #[test]
    fn a_local_write_while_syncing_is_pushed_after_the_event() {
        let rails = rails_with_team();
        let core = core_for(&rails, "local-sync");
        let events = listen(&core);
        core.start_sync().unwrap();
        events.recv_timeout(WAIT).unwrap(); // first cycle's pull
        core.local_write(team_change(), insert_team).unwrap();
        let (_, changes) = events.recv_timeout(WAIT).unwrap();
        assert_eq!(changes, team_change());
        core.stop_sync();
    }

    // ---- JRAN-53: issue query ----

    pub(crate) fn issue_json(description: Option<&str>) -> serde_json::Value {
        serde_json::json!({
            "id": 21, "identifier": "COR-7", "title": "Fix the thing", "priority": "high",
            "estimate": 3, "due_date": "2026-01-05", "description": description,
            "lane": { "id": 11, "name": "In Progress" },
            "assignee": { "id": 7, "name": "Ann" }, "creator": { "id": 7, "name": "Ann" },
            "project": { "id": 31, "name": "Launch" },
            "labels": [{ "id": 41, "name": "bug" }, { "id": 42, "name": "Backend" }],
            "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-02T00:00:00.000Z"
        })
    }

    /// A fake Rails with one team holding one fully-populated issue.
    pub(crate) fn rails_with_issue() -> FakeRails {
        let rails = rails_with_team();
        rails.json("GET", "/api/v1/teams/5/lanes", serde_json::json!([
            { "id": 11, "name": "In Progress", "color": "#3B82F6", "position": 1 }
        ]));
        rails.json("GET", "/api/v1/teams/5/members", serde_json::json!([
            { "id": 7, "team_id": 5, "name": "Ann", "email": "ann@example.com" }
        ]));
        rails.json("GET", "/api/v1/teams/5/labels", serde_json::json!([
            { "id": 41, "team_id": 5, "name": "bug", "color": "#EF4444" },
            { "id": 42, "team_id": 5, "name": "Backend", "color": null }
        ]));
        let project = serde_json::json!({
            "id": 31, "name": "Launch", "description": null, "status": "started", "priority": "no_priority",
            "lead": null, "start_date": null, "due_date": null, "velocity_score": 0,
            "completed_issues_count": 0, "total_issues_count": 1, "progress_percentage": 0,
            "behind_schedule": false, "roadmap_commitment": null,
            "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
        });
        rails.json("GET", "/api/v1/teams/5/projects", serde_json::json!([project.clone()]));
        rails.json("GET", "/api/v1/teams/5/projects/31", project);
        rails.json("GET", "/api/v1/teams/5/issues", serde_json::json!([issue_json(Some("# Hello\n\nSome **body**."))]));
        rails.json("GET", "/api/v1/teams/5/issues/21", issue_json(Some("# Hello\n\nSome **body**.")));
        rails
    }

    /// One full pull on the core's runtime; returns the local id of the issue.
    pub(crate) fn synced_issue(core: &JaitCore) -> String {
        let client = core.client().unwrap().unwrap();
        let report = core.runtime().block_on(jait_data::sync::engine::SyncEngine::full_cycle(&client, core.storage()));
        assert_eq!(report.pull.last_error, None, "{report:?}");
        let conn = core.storage().open().unwrap();
        let team = jait_data::db::queries::all_teams(&conn).unwrap().remove(0);
        jait_data::db::queries::issues_for_team(&conn, &team.id).unwrap().remove(0).id
    }

    #[test]
    fn an_unknown_issue_is_none() {
        let core = open(&tempdir("issue-none"));
        assert_eq!(core.issue("nope".into()).unwrap(), None);
    }

    #[test]
    fn a_synced_issue_comes_back_with_every_field_formatted_for_display() {
        let rails = rails_with_issue();
        let core = core_for(&rails, "issue-synced");
        let id = synced_issue(&core);

        let s = core.issue(id.clone()).unwrap().expect("the issue");

        assert_eq!(s.id, id);
        assert_eq!(s.key, "COR-7");
        assert_eq!(s.title, "Fix the thing");
        assert_eq!(s.body, "# Hello\n\nSome **body**.");
        assert_eq!(s.lane.name, "In Progress");
        assert_eq!(s.lane.color.as_deref(), Some("#3B82F6"));
        assert_eq!((s.priority.value, s.priority.label.as_str()), (1, "High"));
        assert_eq!(s.assignee.as_ref().map(|a| a.name.as_str()), Some("Ann"));
        assert_eq!(
            s.labels.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
            vec!["Backend", "bug"],
            "labels by name, ignoring case"
        );
        assert_eq!(s.labels[1].color.as_deref(), Some("#EF4444"));
        assert_eq!(s.estimate.as_ref().map(|e| e.label.as_str()), Some("3pt"));
        let due = s.due.expect("due date");
        assert_eq!((due.date.as_str(), due.label.as_str()), ("2026-01-05", "Jan 5"));
        assert!(due.overdue, "long past and the issue is still open");
        assert_eq!(s.project.as_ref().map(|p| p.name.as_str()), Some("Launch"));
        assert_eq!(s.comment_count, 0);
        assert!(!s.has_unsynced_changes);
        assert_eq!(s.latest_event.as_ref().map(|e| (e.text.as_str(), e.pending)), Some(("Ann created the issue", false)));
    }

    #[test]
    fn a_bare_issue_has_no_optional_fields() {
        let rails = rails_with_team();
        rails.json("GET", "/api/v1/teams/5/lanes", serde_json::json!([{ "id": 11, "name": "Backlog", "position": 0 }]));
        let mut bare = issue_json(None);
        bare["assignee"] = serde_json::Value::Null;
        bare["project"] = serde_json::Value::Null;
        bare["labels"] = serde_json::json!([]);
        bare["estimate"] = serde_json::Value::Null;
        bare["due_date"] = serde_json::Value::Null;
        bare["priority"] = "no_priority".into();
        bare["lane"] = serde_json::json!({ "id": 11, "name": "Backlog" });
        rails.json("GET", "/api/v1/teams/5/issues", serde_json::json!([bare.clone()]));
        rails.json("GET", "/api/v1/teams/5/issues/21", bare);
        let core = core_for(&rails, "issue-bare");
        let id = synced_issue(&core);

        let s = core.issue(id).unwrap().unwrap();

        assert_eq!(s.body, "");
        assert_eq!(s.priority.label, "No priority");
        assert!(s.assignee.is_none() && s.estimate.is_none() && s.due.is_none() && s.project.is_none());
        assert!(s.labels.is_empty());
    }

    #[test]
    fn comments_are_counted_and_the_latest_event_can_be_a_comment() {
        let rails = rails_with_issue();
        let core = core_for(&rails, "issue-comments");
        let id = synced_issue(&core);
        {
            let conn = core.storage().open().unwrap();
            let ann: String = conn.query_row("SELECT id FROM members WHERE name='Ann'", [], |r| r.get(0)).unwrap();
            for (cid, parent, at) in [("c1", None, "2026-02-01T00:00:00.000Z"), ("c2", Some("c1"), "2026-02-02T00:00:00.000Z")] {
                conn.execute(
                    "INSERT INTO comments (id, issue_id, author_id, body, parent_id, created_at, updated_at) VALUES (?1,?2,?3,'hi',?4,?5,?5)",
                    rusqlite::params![cid, id, ann, parent, at],
                )
                .unwrap();
            }
        }

        let s = core.issue(id).unwrap().unwrap();

        assert_eq!(s.comment_count, 2, "replies count");
        let e = s.latest_event.unwrap();
        assert_eq!((e.text.as_str(), e.at.as_str()), ("Ann commented", "2026-02-02T00:00:00.000Z"));
    }

    #[test]
    fn a_local_edit_shows_at_once_is_flagged_unsynced_and_fires_a_change_event() {
        let rails = rails_with_issue();
        let core = core_for(&rails, "issue-edit");
        let id = synced_issue(&core);
        let events = listen(&core);

        let edited = core
            .local_write(vec![EntityChange { kind: EntityKind::Issue, ids: vec![id.clone()] }], |c| {
                let mut issue = jait_data::db::queries::get_issue(c, &id)?.unwrap();
                issue.title = "Renamed on the phone".into();
                jait_data::db::queries::update_issue_queued(c, &issue).map(|_| ())
            });
        edited.unwrap();

        let (_, changes) = events.recv_timeout(WAIT).expect("a change event for the issue");
        assert_eq!(changes, vec![EntityChange { kind: EntityKind::Issue, ids: vec![id.clone()] }]);
        let s = core.issue(id.clone()).unwrap().unwrap();
        assert_eq!(s.title, "Renamed on the phone");
        assert!(s.has_unsynced_changes);
        assert!(
            s.latest_event.as_ref().is_some_and(|e| e.pending),
            "the edit is a Pending change: {:?}",
            s.latest_event
        );

        // Once the push lands the flag clears.
        rails.on("PATCH", "/api/v1/teams/5/issues/21", |_| {
            jait_data::fake_rails::Reply::ok(serde_json::json!({
                "id": 21, "identifier": "COR-7", "title": "Renamed on the phone", "priority": "high",
                "estimate": 3, "due_date": "2026-01-05", "lane": {"id": 11, "name": "In Progress"},
                "assignee": {"id": 7, "name": "Ann"}, "creator": null, "project": {"id": 31, "name": "Launch"},
                "labels": [], "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-03-01T00:00:00.000Z"
            }))
        });
        let client = core.client().unwrap().unwrap();
        core.runtime().block_on(jait_data::sync::engine::SyncEngine::push_cycle(&client, core.storage()));
        assert!(!core.issue(id).unwrap().unwrap().has_unsynced_changes);
    }

    // ---- JRAN-84: Relations summary on the issue query ----

    /// A core with six synced issues (remote ids 1..=6, one team, one lane).
    fn core_with_six_issues(tag: &str) -> (Arc<JaitCore>, Vec<String>) {
        let rails = rails_with_team();
        rails.json("GET", "/api/v1/teams/5/lanes", serde_json::json!([{ "id": 11, "name": "Backlog", "position": 0 }]));
        let issues: Vec<_> = (1..=6)
            .map(|n| {
                serde_json::json!({
                    "id": n, "identifier": format!("COR-{n}"), "title": format!("Issue {n}"), "priority": "medium",
                    "estimate": null, "due_date": null, "lane": { "id": 11, "name": "Backlog" },
                    "assignee": null, "creator": null, "project": null, "labels": [],
                    "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
                })
            })
            .collect();
        rails.json("GET", "/api/v1/teams/5/issues", serde_json::json!(issues));
        let core = core_for(&rails, tag);
        let client = core.client().unwrap().unwrap();
        let report = core.runtime().block_on(jait_data::sync::engine::SyncEngine::full_cycle(&client, core.storage()));
        assert_eq!(report.pull.last_error, None);
        let conn = core.storage().open().unwrap();
        let ids = (1..=6)
            .map(|n| conn.query_row("SELECT id FROM issues WHERE remote_id = ?1", [n], |r| r.get(0)).unwrap())
            .collect();
        (core, ids)
    }

    fn link(core: &JaitCore, kind: LinkKind, a: &str, b: &str) {
        assert_eq!(core.add_link(a.into(), kind, b.into()).unwrap(), LinkOutcome::Done);
    }

    #[test]
    fn an_issue_with_no_relations_has_an_empty_relations_summary() {
        let (core, ids) = core_with_six_issues("rel-empty");
        let r = core.issue(ids[0].clone()).unwrap().unwrap().relations;
        assert!(!r.has_any);
        assert_eq!(r.parent, None);
        assert_eq!((r.sub_issues_done, r.sub_issues_total), (0, 0));
        assert_eq!((r.blocked_by_open, r.blocks, r.related), (0, 0, 0));
    }

    #[test]
    fn relations_summary_counts_parent_sub_issues_blockers_blocks_and_related() {
        let (core, ids) = core_with_six_issues("rel-counts");
        let [a, b, c, d, e, f] = <[String; 6]>::try_from(ids).unwrap();
        // a: child of f; has sub-issues b and c; blocked by d; blocks e (and b); relates to f, duplicates c.
        core.add_sub_issue(a.clone(), b.clone()).unwrap();
        core.add_sub_issue(a.clone(), c.clone()).unwrap();
        core.add_sub_issue(f.clone(), a.clone()).unwrap();
        link(&core, LinkKind::BlockedBy, &a, &d);
        link(&core, LinkKind::Blocks, &a, &e);
        link(&core, LinkKind::Blocks, &a, &b);
        link(&core, LinkKind::RelatesTo, &a, &f);
        link(&core, LinkKind::Duplicates, &c, &a);
        // c is finished.
        core.storage().open().unwrap()
            .execute("UPDATE issues SET completed_at = '2026-02-01T00:00:00.000Z' WHERE id = ?1", [&c])
            .unwrap();

        let r = core.issue(a).unwrap().unwrap().relations;

        assert!(r.has_any);
        let p = r.parent.expect("parent");
        assert_eq!((p.id.as_str(), p.key.as_str(), p.title.as_str()), (f.as_str(), "COR-6", "Issue 6"));
        assert_eq!((r.sub_issues_done, r.sub_issues_total), (1, 2));
        assert_eq!(r.blocked_by_open, 1);
        assert_eq!(r.blocks, 2);
        assert_eq!(r.related, 2, "relates and duplicates, either direction");
    }

    #[test]
    fn a_closed_blocker_does_not_count() {
        let (core, ids) = core_with_six_issues("rel-closed");
        let (a, d, e) = (ids[0].clone(), ids[3].clone(), ids[4].clone());
        link(&core, LinkKind::BlockedBy, &a, &d);
        link(&core, LinkKind::BlockedBy, &a, &e);
        let conn = core.storage().open().unwrap();
        conn.execute("UPDATE issues SET completed_at = '2026-02-01T00:00:00.000Z' WHERE id = ?1", [&d]).unwrap();
        conn.execute("UPDATE issues SET canceled_at = '2026-02-01T00:00:00.000Z' WHERE id = ?1", [&e]).unwrap();

        let r = core.issue(a).unwrap().unwrap().relations;

        assert_eq!(r.blocked_by_open, 0);
        assert!(r.has_any, "the links still exist");
    }

    // ---- JRAN-65: quick lookups ----

    #[test]
    fn an_unknown_key_or_handle_is_none_not_an_error() {
        let core = open(&tempdir("lookup-none"));
        assert_eq!(core.issue_summary("COR-7".into()).unwrap(), None);
        assert_eq!(core.issue_summary("junk".into()).unwrap(), None);
        assert_eq!(core.issue_summary("COR-x".into()).unwrap(), None);
        assert_eq!(core.member_summary("ann".into()).unwrap(), None);
        assert_eq!(core.member_summary("".into()).unwrap(), None);
    }

    #[test]
    fn a_known_key_returns_the_hover_card_summary() {
        let rails = rails_with_issue();
        let core = core_for(&rails, "lookup-issue");
        let id = synced_issue(&core);

        let s = core.issue_summary("COR-7".into()).unwrap().expect("the issue");
        assert_eq!(s.id, id);
        assert_eq!(s.key, "COR-7");
        assert_eq!(s.title, "Fix the thing");
        assert_eq!(s.lane_name, "In Progress");
        assert_eq!(s.lane_color.as_deref(), Some("#3B82F6"));
        assert_eq!(s.assignee_name.as_deref(), Some("Ann"));
        assert_eq!(s.priority_label, "High");

        // Case and a leading # do not matter; another number or team is unknown.
        assert_eq!(core.issue_summary("#cor-7".into()).unwrap(), Some(s));
        assert_eq!(core.issue_summary("COR-8".into()).unwrap(), None);
        assert_eq!(core.issue_summary("XYZ-7".into()).unwrap(), None);
    }

    #[test]
    fn a_known_handle_returns_the_member_and_an_unknown_one_none() {
        let rails = rails_with_issue();
        let core = core_for(&rails, "lookup-member");
        synced_issue(&core);

        let m = core.member_summary("@ann".into()).unwrap().expect("the member");
        assert_eq!((m.name.as_str(), m.handle.as_str()), ("Ann", "Ann"));
        assert_eq!(core.member_summary("ANN".into()).unwrap(), Some(m));
        assert_eq!(core.member_summary("bob".into()).unwrap(), None);
    }

    #[test]
    fn a_local_edit_shows_in_the_summary_at_once() {
        let rails = rails_with_issue();
        let core = core_for(&rails, "lookup-edit");
        let id = synced_issue(&core);
        core.storage()
            .open()
            .and_then(|c| {
                let mut issue = jait_data::db::queries::get_issue(&c, &id)?.unwrap();
                issue.title = "Renamed".into();
                jait_data::db::queries::update_issue_queued(&c, &issue).map(|_| ())
            })
            .unwrap();
        assert_eq!(core.issue_summary("COR-7".into()).unwrap().unwrap().title, "Renamed");
    }
}
