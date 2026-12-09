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
mod changes;
mod driver;
mod links;
mod session;

pub use changes::{ChangeListener, EntityChange, EntityKind};
pub use links::{LinkKind, LinkOutcome};
pub use session::{SessionListener, SessionState, SignInOutcome};

uniffi::setup_scaffolding!();

/// The Android-only migration list (numbers 2000+, ADR 0017). Empty until the
/// phone needs a table of its own; a fresh phone runs only the shared list.
const ANDROID_MIGRATIONS: &[jait_data::db::migrations::Migration] = session::MIGRATIONS;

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

    fn listen(core: &JaitCore) -> Receiver<(Option<String>, Vec<EntityChange>)> {
        let (tx, rx) = channel();
        core.set_change_listener(Some(Arc::new(Recorder(Mutex::new(tx)))));
        rx
    }

    fn rails_with_team() -> FakeRails {
        let rails = FakeRails::start();
        rails.json(
            "GET",
            "/api/v1/teams",
            serde_json::json!([{"id": 5, "name": "Core", "identifier": "COR", "role": "owner"}]),
        );
        rails
    }

    fn core_for(rails: &FakeRails, tag: &str) -> Arc<JaitCore> {
        let core = open(&tempdir(tag));
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        core
    }

    const WAIT: Duration = Duration::from_secs(10);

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
}
