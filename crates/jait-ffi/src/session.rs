//! Session handling (JRAN-124, ADR 0014): who the local data belongs to, the
//! 401 "signed out" state, the sign-out wipe, and same vs different user on
//! sign-in. Its own `#[uniffi::export]` block, as the recipe asks.
//!
//! The rules, as the screens see them:
//! - A 401 on any sync cycle stops sync and flips [`SessionState`] to
//!   `SignedOut`. Data and the queue stay. Local writes keep queuing.
//! - [`JaitCore::sign_in`] asks the server who the token belongs to. The same
//!   user as the data's owner keeps everything (the queue replays on the next
//!   cycle); a different user is wiped first, but only with `confirm_wipe`
//!   (otherwise `WipeRequired { unsynced }` and nothing changes); data with no
//!   known owner is wiped first.
//! - [`JaitCore::sign_out`] stops sync, wipes the database and the Files root,
//!   and forgets the credentials. The app reports [`JaitCore::unsynced_count`]
//!   to the user before calling it.

use std::sync::{Arc, Mutex};

use jait_data::api::{users, ApiError};
use jait_data::db::migrations::Migration;

use crate::{CoreError, EntityChange, EntityKind, JaitCore};

/// Android migration 2000: which user the local data belongs to. One row.
pub(crate) const MIGRATION_2000: Migration = Migration {
    version: 2000,
    name: "session_owner",
    up: "CREATE TABLE IF NOT EXISTS session_owner (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            user_id INTEGER NOT NULL
         );",
};

/// Android migration 2002: the signed-in user's display name, from `/me`.
pub(crate) const MIGRATION_2002: Migration = Migration {
    version: 2002,
    name: "session_owner_name",
    up: "ALTER TABLE session_owner ADD COLUMN name TEXT;",
};

/// Whether the core may sync. Starts `Active`; a 401 or a sign-out flips it,
/// and a successful [`JaitCore::sign_in`] flips it back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SessionState {
    Active,
    /// The server rejected the token (revoked or expired), or the user signed
    /// out. Sync will not start until `sign_in` succeeds.
    SignedOut,
}

/// What `sign_in` did with the data already on the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SignInOutcome {
    /// The local database was empty (or had no known owner and was cleared).
    NewUser,
    /// Same user as the data's owner: data and queued edits kept, the queue
    /// replays on the next cycle.
    SameUser,
    /// A different user, and `confirm_wipe` was true: everything of the
    /// previous user was wiped first.
    DifferentUser,
    /// A different user, and `confirm_wipe` was false: NOTHING was changed (no
    /// wipe, no new credentials, session state untouched). `unsynced` queued
    /// edits would be lost. Warn, then call `sign_in` again with
    /// `confirm_wipe = true`.
    WipeRequired { unsynced: u32 },
}

/// Told when the session state flips because of the server (a 401).
///
/// THREADING: unlike `ChangeListener`, this is called on a `jait-tokio` runtime
/// thread (a JNA-attached `Thread-N` in Kotlin). Hop off it before touching UI
/// and return quickly. Never called for changes the app itself made
/// (`sign_in`, `sign_out`), which return the new state directly.
#[uniffi::export(with_foreign)]
pub trait SessionListener: Send + Sync {
    fn on_session_state(&self, state: SessionState);
}

#[derive(Clone)]
pub(crate) struct Session(Arc<Mutex<Inner>>);

struct Inner {
    state: SessionState,
    listener: Option<Arc<dyn SessionListener>>,
}

impl Session {
    pub(crate) fn new() -> Self {
        Session(Arc::new(Mutex::new(Inner { state: SessionState::Active, listener: None })))
    }

    pub(crate) fn state(&self) -> SessionState {
        self.0.lock().unwrap().state
    }

    fn set(&self, state: SessionState) -> bool {
        let mut i = self.0.lock().unwrap();
        let changed = i.state != state;
        i.state = state;
        changed
    }

    /// The driver saw a 401: flip to `SignedOut` and tell the listener once.
    pub(crate) fn token_rejected(&self) {
        let listener = {
            let mut i = self.0.lock().unwrap();
            if i.state == SessionState::SignedOut {
                return;
            }
            i.state = SessionState::SignedOut;
            i.listener.clone()
        };
        if let Some(l) = listener {
            l.on_session_state(SessionState::SignedOut);
        }
    }
}

fn storage_err(e: impl std::fmt::Display) -> CoreError {
    CoreError::Storage(e.to_string())
}

#[uniffi::export]
impl JaitCore {
    /// Register (or remove, with `None`) the listener for a 401 flipping the
    /// session to `SignedOut`. Also read [`JaitCore::session_state`] at launch.
    pub fn set_session_listener(&self, listener: Option<Arc<dyn SessionListener>>) {
        self.session.0.lock().unwrap().listener = listener;
    }

    /// `Active`, or `SignedOut` after a 401 or a sign-out.
    pub fn session_state(&self) -> SessionState {
        self.session.state()
    }

    /// How many edits are queued and not yet on the server. Show it in the
    /// sign-out warning. Blocking SQLite read; call off the main thread.
    pub fn unsynced_count(&self) -> Result<u32, CoreError> {
        let conn = self.storage.open().map_err(storage_err)?;
        let n = jait_data::db::sync_queue::pending_count(&conn).map_err(storage_err)?;
        Ok(n.max(0) as u32)
    }

    /// Sign in with a token: check it with the server, decide what to do with
    /// the data already on the phone, then adopt the credentials and make the
    /// session `Active`. Does not start sync; call `start_sync` after.
    ///
    /// A different user's data is only wiped when `confirm_wipe` is true. With
    /// false it returns `WipeRequired { unsynced }` and changes nothing; the
    /// app warns, then repeats the call with true. Same user and new user
    /// ignore the flag.
    ///
    /// Blocks on one `GET /me`: call it off the main thread, never from a
    /// callback. Errors: `Unauthorized` (token rejected; nothing changes),
    /// `Network`, `InvalidBaseUrl`, `MissingToken`, `Storage`.
    pub fn sign_in(&self, base_url: String, token: String, confirm_wipe: bool) -> Result<SignInOutcome, CoreError> {
        let (base_url, token) = crate::normalise_credentials(base_url, token)?;
        let client = jait_data::api::ApiClient::new(&base_url, &token).map_err(|e| CoreError::Setup(e.to_string()))?;
        let me = self.runtime.block_on(users::me(&client)).map_err(|e| match e {
            ApiError::Unauthorized(_) => CoreError::Unauthorized,
            other => CoreError::Network(other.to_string()),
        })?;
        let owner = self.owner().map_err(storage_err)?;
        let outcome = match owner {
            Some(id) if id == me.id => SignInOutcome::SameUser,
            Some(_) if !confirm_wipe => {
                return Ok(SignInOutcome::WipeRequired { unsynced: self.unsynced_count()? });
            }
            Some(_) => {
                self.wipe_everything()?;
                SignInOutcome::DifferentUser
            }
            None => {
                // Data of unknown ownership must not leak into this account.
                self.wipe_everything()?;
                SignInOutcome::NewUser
            }
        };
        let conn = self.storage.open().map_err(storage_err)?;
        conn.execute("INSERT OR REPLACE INTO session_owner (id, user_id, name) VALUES (1, ?1, ?2)", rusqlite::params![me.id, me.name])
            .map_err(storage_err)?;
        *self.settings.lock().unwrap() = crate::CoreSettings { base_url: Some(base_url), token: Some(token) };
        self.session.set(SessionState::Active);
        Ok(outcome)
    }

    /// Sign out locally: stop sync, delete every row (database and queue) and
    /// the cached files, forget the credentials, and go `SignedOut`. The
    /// unsynced edits are gone: warn with `unsynced_count` first. Revoking the
    /// token on the server is a separate call made first: `revoke_current_token`.
    ///
    /// Blocks until the sync task has really stopped; call off the main thread.
    pub fn sign_out(&self) -> Result<(), CoreError> {
        self.wipe_everything()?;
        self.storage.open().map_err(storage_err)?
            .execute("UPDATE session_owner SET name = NULL", [])
            .map_err(storage_err)?;
        *self.settings.lock().unwrap() = crate::CoreSettings { base_url: None, token: None };
        self.session.set(SessionState::SignedOut);
        Ok(())
    }

    /// The signed-in user's display name (what `/me` reports, as desktop shows
    /// it), or null when nobody is signed in (never signed in, or signed out).
    /// Synchronous SQLite read: call off the main thread.
    pub fn current_user_name(&self) -> Result<Option<String>, CoreError> {
        let conn = self.storage.open().map_err(storage_err)?;
        // A phone signed in before the name was kept falls back to the team member row.
        match conn.query_row(
            "SELECT COALESCE(name, (SELECT m.name FROM members m WHERE m.remote_id = user_id LIMIT 1))
             FROM session_owner WHERE id = 1",
            [],
            |r| r.get(0),
        ) {
            Ok(name) => Ok(name),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(storage_err(e)),
        }
    }

    /// Trade a one-time pairing code (from the desktop's "Sign in a phone" QR) for
    /// a user token named `name` in the web `/api-tokens` list. Works before
    /// sign-in: it uses no token, and changes nothing locally. Pass the result to
    /// `sign_in`.
    ///
    /// Errors: `InvalidBaseUrl`, `MissingToken` (blank code), `Unauthorized`
    /// (code wrong, used or expired), `RateLimited` (429), `Network` (anything
    /// else, including an unreachable server).
    ///
    /// Blocks on one request: call it off the main thread, never from a callback.
    pub fn exchange_pairing_code(&self, base_url: String, code: String, name: String) -> Result<String, CoreError> {
        let (base_url, code) = crate::normalise_credentials(base_url, code)?;
        let client = jait_data::api::ApiClient::anonymous(&base_url).map_err(|e| CoreError::Setup(e.to_string()))?;
        match self.runtime.block_on(jait_data::api::device_tokens::exchange_code(&client, &code, &name)) {
            Ok(t) => Ok(t.token),
            Err(ApiError::Unauthorized(_)) => Err(CoreError::Unauthorized),
            Err(ApiError::Server { status: 429, .. }) => Err(CoreError::RateLimited),
            Err(e) => Err(CoreError::Network(e.to_string())),
        }
    }

    /// Revoke the stored token on the server (`DELETE /api/v1/tokens/current`).
    /// The app's sign-out calls this, then `sign_out` to wipe. It changes
    /// nothing locally: no wipe, no sign-out, credentials and session state stay.
    ///
    /// A 401 counts as success (the token was already revoked). Errors:
    /// `MissingToken` (no credentials set: nothing to revoke) and `Network(message)` when the server could not be
    /// reached or answered with anything else. On `Network` the token may still
    /// be active: tell the user to revoke it on the web `/api-tokens` page, and
    /// let them still sign out locally.
    ///
    /// Blocks on one request: call it off the main thread, never from a callback.
    pub fn revoke_current_token(&self) -> Result<(), CoreError> {
        let client = self
            .client()
            .ok_or(CoreError::MissingToken)?
            .map_err(|e| CoreError::Setup(e.to_string()))?;
        match self.runtime.block_on(users::revoke_current_token(&client)) {
            Ok(()) | Err(ApiError::Unauthorized(_)) => Ok(()),
            Err(e) => Err(CoreError::Network(e.to_string())),
        }
    }
}

impl JaitCore {
    fn owner(&self) -> rusqlite::Result<Option<i64>> {
        let conn = self.storage.open()?;
        match conn.query_row("SELECT user_id FROM session_owner WHERE id = 1", [], |r| r.get(0)) {
            Ok(id) => Ok(Some(id)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Stop sync (and wait for the task to be gone, so it cannot write into the
    /// wiped database), empty every table but the migration ledger, empty the
    /// Files root, and tell the listener every kind changed.
    fn wipe_everything(&self) -> Result<(), CoreError> {
        let running = self.sync.lock().unwrap().take();
        if let Some(r) = running {
            r.task.abort();
            let _ = self.runtime.block_on(r.task);
        }
        let mut conn = self.storage.open().map_err(storage_err)?;
        let had_rows: bool = ["teams", "sync_queue"].iter().any(|t| {
            conn.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {t})"), [], |r| r.get(0)).unwrap_or(false)
        });
        // Foreign keys off: the tables are emptied in one transaction, in any order.
        conn.pragma_update(None, "foreign_keys", "OFF").map_err(storage_err)?;
        let result = (|| -> rusqlite::Result<()> {
            let tx = conn.transaction()?;
            let tables: Vec<String> = {
                let mut stmt = tx.prepare(
                    "SELECT name FROM sqlite_master WHERE type = 'table'
                       AND name NOT LIKE 'sqlite_%' AND name != 'schema_migrations'",
                )?;
                let rows = stmt.query_map([], |r| r.get(0))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            for t in tables {
                tx.execute(&format!("DELETE FROM \"{t}\""), [])?;
            }
            tx.execute("DELETE FROM sqlite_sequence", []).ok();
            tx.commit()
        })();
        let _ = conn.pragma_update(None, "foreign_keys", "ON");
        result.map_err(storage_err)?;
        let root = self.storage.files_root();
        if root.exists() {
            std::fs::remove_dir_all(root).map_err(storage_err)?;
        }
        std::fs::create_dir_all(root).map_err(storage_err)?;
        if had_rows {
            self.emitter.emit(EntityKind::ALL.iter().map(|k| EntityChange { kind: *k, ids: vec![] }).collect());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_data::db::queries;
    use jait_data::fake_rails::{FakeRails, Reply};
    use serde_json::json;
    use std::path::Path;
    use std::sync::mpsc::{channel, Sender};
    use std::time::{Duration, Instant};

    // Failure bound only: every wait returns the moment its event or condition arrives. A full
    // pull is ~45 serial requests, so on an oversubscribed machine 10s was too tight.
    const WAIT: Duration = Duration::from_secs(60);

    struct Recorder(Mutex<Sender<SessionState>>);
    impl SessionListener for Recorder {
        fn on_session_state(&self, state: SessionState) {
            let _ = self.0.lock().unwrap().send(state);
        }
    }

    fn issue_json(title: &str) -> serde_json::Value {
        json!({
            "id": 21, "identifier": "COR-1", "title": title, "priority": "medium",
            "estimate": null, "due_date": null, "lane": { "id": 11, "name": "Backlog" },
            "assignee": null, "creator": null, "project": null, "labels": [],
            "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
        })
    }

    fn rails() -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([{ "id": 5, "name": "Core", "identifier": "COR", "role": "owner" }]));
        rails.json("GET", "/api/v1/teams/5/lanes", json!([{ "id": 11, "name": "Backlog", "color": "#6B7280", "position": 0 }]));
        rails.json("GET", "/api/v1/teams/5/issues", json!([issue_json("From the server")]));
        rails.on("PATCH", "/api/v1/teams/5/issues/21", |_| Reply::ok(issue_json("Edited offline")));
        rails
    }

    fn me_as(rails: &FakeRails, id: i64) {
        rails.json(
            "GET",
            "/api/v1/me",
            json!({"id": id, "name": "U", "email": "u@example.com", "token": {"name": "t", "scopes": ["read", "write"]}}),
        );
    }

    /// The token was revoked: real Rails answers 401 to everything.
    fn reject_token(rails: &FakeRails) {
        for (method, path) in [("GET", "/api/v1/me"), ("GET", "/api/v1/teams"), ("PATCH", "/api/v1/teams/5/issues/21")] {
            rails.on(method, path, |_| Reply { status: 401, body: json!({"error": "unauthorized"}) });
        }
    }

    /// A new, valid token for user `id`: the routes answer again.
    fn accept_token(rails: &FakeRails, id: i64) {
        me_as(rails, id);
        rails.json("GET", "/api/v1/teams", json!([{ "id": 5, "name": "Core", "identifier": "COR", "role": "owner" }]));
        rails.on("PATCH", "/api/v1/teams/5/issues/21", |_| Reply::ok(issue_json("Edited offline")));
    }

    fn core(tag: &str) -> (Arc<JaitCore>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("jait-ffi-session-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        (core, dir)
    }

    fn wait_until(what: &str, f: impl Fn() -> bool) {
        let end = Instant::now() + WAIT;
        while !f() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Signed in as user 7 and synced once, so the phone holds a team and an issue.
    fn synced(tag: &str, rails: &FakeRails) -> (Arc<JaitCore>, std::path::PathBuf) {
        let (core, dir) = core(tag);
        assert_eq!(core.sign_in(rails.base_url().into(), "tok".into(), false).unwrap(), SignInOutcome::NewUser);
        core.start_sync().unwrap();
        wait_until("first pull", || {
            let conn = core.storage.open().unwrap();
            queries::all_teams(&conn)
                .unwrap()
                .first()
                .is_some_and(|t| !queries::issues_for_team(&conn, &t.id).unwrap().is_empty())
        });
        // Stop, and wait for the task to be gone so it holds no SQLite lock.
        let running = core.sync.lock().unwrap().take().unwrap();
        running.task.abort();
        let _ = core.runtime.block_on(running.task);
        (core, dir)
    }

    /// An edit made on the phone, left in the queue.
    fn queue_an_edit(core: &JaitCore) {
        let conn = core.storage.open().unwrap();
        let team = queries::all_teams(&conn).unwrap().remove(0);
        let mut issue = queries::issues_for_team(&conn, &team.id).unwrap().remove(0);
        issue.title = "Edited offline".into();
        queries::update_issue_queued(&conn, &issue).unwrap();
    }

    fn table_rows(core: &JaitCore) -> i64 {
        let conn = core.storage.open().unwrap();
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT IN ('schema_migrations','session_owner')")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .flatten()
            .collect();
        tables
            .iter()
            .map(|t| conn.query_row(&format!("SELECT COUNT(*) FROM \"{t}\""), [], |r| r.get::<_, i64>(0)).unwrap())
            .sum()
    }

    #[test]
    fn a_401_stops_sync_and_reports_signed_out_but_keeps_data_and_queue() {
        let rails = rails();
        let (core, _dir) = synced("401", &rails);
        queue_an_edit(&core);
        let (tx, states) = channel();
        core.set_session_listener(Some(Arc::new(Recorder(Mutex::new(tx)))));
        assert_eq!(core.session_state(), SessionState::Active);

        reject_token(&rails);
        core.start_sync().unwrap();

        assert_eq!(states.recv_timeout(WAIT).unwrap(), SessionState::SignedOut);
        assert_eq!(core.session_state(), SessionState::SignedOut);
        wait_until("the driver to stop", || !core.is_syncing());
        assert_eq!(core.team_list().unwrap().len(), 1, "data kept");
        assert_eq!(core.unsynced_count().unwrap(), 1, "queue kept");
        // No more cycles run, and sync will not start until sign-in.
        let seen = rails.requests().len();
        assert!(matches!(core.start_sync(), Err(CoreError::SignedOut)));
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(rails.requests().len(), seen);
    }

    #[test]
    fn edits_made_while_signed_out_still_queue() {
        let rails = rails();
        let (core, _dir) = synced("queue-while-out", &rails);
        reject_token(&rails);
        core.start_sync().unwrap();
        wait_until("signed out", || core.session_state() == SessionState::SignedOut);
        queue_an_edit(&core);
        assert_eq!(core.unsynced_count().unwrap(), 1);
    }

    #[test]
    fn signing_back_in_as_the_same_user_replays_the_queue() {
        let rails = rails();
        let (core, _dir) = synced("same", &rails);
        queue_an_edit(&core);
        reject_token(&rails);
        core.start_sync().unwrap();
        wait_until("signed out", || core.session_state() == SessionState::SignedOut);
        let rejected_pushes = rails.requests_to("PATCH", "/api/v1/teams/5/issues/21").len();

        accept_token(&rails, 7);
        assert_eq!(core.sign_in(rails.base_url().into(), "new-token".into(), false).unwrap(), SignInOutcome::SameUser);
        assert_eq!(core.session_state(), SessionState::Active);
        assert_eq!(core.unsynced_count().unwrap(), 1, "nothing was dropped by signing in");
        core.start_sync().unwrap();

        wait_until("the queued edit to land", || {
            rails.requests_to("PATCH", "/api/v1/teams/5/issues/21").len() > rejected_pushes
        });
        wait_until("the queue to drain", || core.unsynced_count().unwrap() == 0);
        assert_eq!(core.team_list().unwrap().len(), 1);
        core.stop_sync();
    }

    #[test]
    fn a_different_user_wipes_everything_before_the_first_pull() {
        let rails = rails();
        let (core, _dir) = synced("other", &rails);
        queue_an_edit(&core);
        reject_token(&rails);
        core.start_sync().unwrap();
        wait_until("signed out", || core.session_state() == SessionState::SignedOut);

        let pushes_before = rails.requests_to("PATCH", "/api/v1/teams/5/issues/21").len();
        accept_token(&rails, 8);
        rails.json("GET", "/api/v1/teams", json!([])); // user 8 has no teams
        let pulls_before = rails.requests_to("GET", "/api/v1/teams").len();
        assert_eq!(core.sign_in(rails.base_url().into(), "other-token".into(), true).unwrap(), SignInOutcome::DifferentUser);

        // Wiped at sign-in, before any pull ran.
        assert_eq!(rails.requests_to("GET", "/api/v1/teams").len(), pulls_before);
        assert!(core.team_list().unwrap().is_empty());
        assert_eq!(core.unsynced_count().unwrap(), 0);
        core.start_sync().unwrap();
        wait_until("first cycle", || rails.requests_to("GET", "/api/v1/teams").len() > pulls_before);
        assert_eq!(
            rails.requests_to("PATCH", "/api/v1/teams/5/issues/21").len(),
            pushes_before,
            "user 7's edit was never sent as user 8"
        );
        core.stop_sync();
    }

    #[test]
    fn a_different_user_without_confirmation_changes_nothing_and_reports_the_unsynced_count() {
        let rails = rails();
        let (core, _dir) = synced("other-unconfirmed", &rails);
        queue_an_edit(&core);
        reject_token(&rails);
        core.start_sync().unwrap();
        wait_until("signed out", || core.session_state() == SessionState::SignedOut);
        let before = core.settings();

        accept_token(&rails, 8);
        let out = core.sign_in(rails.base_url().into(), "other-token".into(), false).unwrap();
        assert_eq!(out, SignInOutcome::WipeRequired { unsynced: 1 });
        assert_eq!(core.session_state(), SessionState::SignedOut);
        assert_eq!(core.settings(), before, "credentials not adopted");
        assert_eq!(core.unsynced_count().unwrap(), 1);
        assert_eq!(core.team_list().unwrap().len(), 1);

        // Confirming does the wipe.
        let out = core.sign_in(rails.base_url().into(), "other-token".into(), true).unwrap();
        assert_eq!(out, SignInOutcome::DifferentUser);
        assert_eq!(core.unsynced_count().unwrap(), 0);
        assert_eq!(core.session_state(), SessionState::Active);
    }

    #[test]
    fn the_same_user_signs_in_without_confirmation() {
        let rails = rails();
        let (core, _dir) = synced("same-unconfirmed", &rails);
        queue_an_edit(&core);
        assert_eq!(core.sign_in(rails.base_url().into(), "t2".into(), false).unwrap(), SignInOutcome::SameUser);
        assert_eq!(core.unsynced_count().unwrap(), 1);
    }

    #[test]
    fn the_signed_in_users_name_is_known_after_sign_in_and_gone_after_sign_out() {
        let rails = rails();
        me_as(&rails, 7);
        let (core, _dir) = core("user-name");
        assert_eq!(core.current_user_name().unwrap(), None, "nobody signed in yet");
        core.sign_in(rails.base_url().into(), "tok".into(), false).unwrap();
        assert_eq!(core.current_user_name().unwrap().as_deref(), Some("U"));
        core.sign_out().unwrap();
        assert_eq!(core.current_user_name().unwrap(), None);
    }

    #[test]
    fn sign_out_leaves_an_empty_database_and_no_credentials() {
        let rails = rails();
        let (core, dir) = synced("out", &rails);
        queue_an_edit(&core);
        std::fs::create_dir_all(dir.join("files/cache")).unwrap();
        std::fs::write(dir.join("files/cache/x.png"), b"x").unwrap();
        // Counted before sync starts: once it runs, the push may drain the queue at any moment.
        assert_eq!(core.unsynced_count().unwrap(), 1, "the warning count");
        core.start_sync().unwrap();

        core.sign_out().unwrap();

        assert!(!core.is_syncing());
        assert_eq!(table_rows(&core), 0);
        assert_eq!(core.unsynced_count().unwrap(), 0);
        assert!(core.team_list().unwrap().is_empty());
        assert_eq!(core.settings(), crate::CoreSettings { base_url: None, token: None });
        assert!(!Path::new(&dir.join("files/cache/x.png")).exists());
        assert_eq!(core.session_state(), SessionState::SignedOut);
        assert!(core.start_sync().is_err());
    }

    #[test]
    fn revoking_calls_delete_current_token_and_changes_nothing_locally() {
        let rails = rails();
        rails.on("DELETE", "/api/v1/tokens/current", |_| Reply { status: 204, body: serde_json::Value::Null });
        let (core, _dir) = synced("revoke", &rails);
        queue_an_edit(&core);
        let rows = table_rows(&core);

        core.revoke_current_token().unwrap();

        assert_eq!(rails.requests_to("DELETE", "/api/v1/tokens/current").len(), 1);
        // Not a sign-out: data, queue, credentials and session state all stay.
        assert_eq!(table_rows(&core), rows);
        assert_eq!(core.unsynced_count().unwrap(), 1);
        assert_eq!(core.settings().token.as_deref(), Some("tok"));
        assert_eq!(core.session_state(), SessionState::Active);
    }

    #[test]
    fn a_401_on_revoke_means_already_revoked_and_is_success() {
        let rails = rails();
        rails.on("DELETE", "/api/v1/tokens/current", |_| Reply { status: 401, body: json!({"error": "unauthorized"}) });
        let (core, _dir) = synced("revoke401", &rails);

        core.revoke_current_token().unwrap();

        assert_eq!(core.session_state(), SessionState::Active, "revoke never flips the session itself");
        assert_eq!(core.team_list().unwrap().len(), 1);
    }

    #[test]
    fn revoking_with_the_server_unreachable_is_a_network_error_that_wipes_nothing() {
        let rails = rails();
        let (core, _dir) = synced("revokenet", &rails);
        // Point the core at a port nothing listens on.
        let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", dead.local_addr().unwrap());
        drop(dead);
        *core.settings.lock().unwrap() = crate::CoreSettings { base_url: Some(url), token: Some("tok".into()) };

        assert!(matches!(core.revoke_current_token(), Err(CoreError::Network(_))));
        assert_eq!(core.team_list().unwrap().len(), 1);
        assert_eq!(core.session_state(), SessionState::Active);
    }

    #[test]
    fn a_server_error_on_revoke_is_a_network_error() {
        let rails = rails();
        rails.on("DELETE", "/api/v1/tokens/current", |_| Reply { status: 500, body: json!({"error": "boom"}) });
        let (core, _dir) = synced("revoke500", &rails);
        assert!(matches!(core.revoke_current_token(), Err(CoreError::Network(_))));
    }

    #[test]
    fn revoking_without_credentials_is_missing_token() {
        let (core, _dir) = core("revokenone");
        assert!(matches!(core.revoke_current_token(), Err(CoreError::MissingToken)));
    }

    #[test]
    fn after_sign_out_the_next_sign_in_starts_clean_even_as_the_same_user() {
        let rails = rails();
        let (core, _dir) = synced("out-in", &rails);
        queue_an_edit(&core);
        core.sign_out().unwrap();
        assert_eq!(core.sign_in(rails.base_url().into(), "tok".into(), false).unwrap(), SignInOutcome::NewUser);
        assert_eq!(core.unsynced_count().unwrap(), 0);
    }

    #[test]
    fn a_wipe_tells_the_listener_every_kind_changed() {
        let rails = rails();
        let (core, _dir) = synced("event", &rails);
        let (tx, rx) = channel();
        struct L(Mutex<Sender<Vec<EntityChange>>>);
        impl crate::ChangeListener for L {
            fn on_changes(&self, c: Vec<EntityChange>) {
                let _ = self.0.lock().unwrap().send(c);
            }
        }
        core.set_change_listener(Some(Arc::new(L(Mutex::new(tx)))));
        core.sign_out().unwrap();
        let changes = rx.recv_timeout(WAIT).unwrap();
        assert!(changes.iter().any(|c| c.kind == EntityKind::Team));
        assert_eq!(changes.len(), EntityKind::ALL.len());
    }

    #[test]
    fn a_rejected_token_at_sign_in_changes_nothing() {
        let rails = rails();
        let (core, _dir) = synced("bad-token", &rails);
        queue_an_edit(&core);
        reject_token(&rails);
        let err = core.sign_in(rails.base_url().into(), "revoked".into(), false).unwrap_err();
        assert!(matches!(err, CoreError::Unauthorized));
        assert_eq!(core.unsynced_count().unwrap(), 1);
        assert_eq!(core.team_list().unwrap().len(), 1);
    }

    #[test]
    fn data_with_no_known_owner_is_not_handed_to_whoever_signs_in() {
        let rails = rails();
        let (core, _dir) = synced("no-owner", &rails);
        core.storage.open().unwrap().execute("DELETE FROM session_owner", []).unwrap();
        assert_eq!(core.sign_in(rails.base_url().into(), "tok".into(), false).unwrap(), SignInOutcome::NewUser);
        assert!(core.team_list().unwrap().is_empty());
    }

    #[test]
    fn the_android_list_does_not_reuse_a_shared_number_and_stays_in_its_range() {
        for m in [&MIGRATION_2000] {
            assert!(m.version >= 2000);
            assert!(jait_data::db::migrations::SHARED.iter().all(|s| s.version != m.version));
        }
    }

    #[test]
    fn a_pairing_code_is_traded_for_a_token_with_no_sign_in() {
        let rails = FakeRails::start();
        rails.on("POST", "/api/v1/device_tokens/exchange", |_| Reply::ok(json!({ "token": "tok-from-exchange" })));
        let (core, _dir) = core("exchange");
        let state = core.session_state();
        let token = core
            .exchange_pairing_code(format!("{}/", rails.base_url()), " 3mJr7AoUXx2Wqd5Tq9ZhKbPn ".into(), "Android · Pixel 8".into())
            .unwrap();
        assert_eq!(token, "tok-from-exchange");
        let sent = rails.requests_to("POST", "/api/v1/device_tokens/exchange");
        assert_eq!(sent.len(), 1);
        // Assumed shape: the code and the name the token should carry in /api-tokens.
        assert_eq!(sent[0].body, Some(json!({ "code": "3mJr7AoUXx2Wqd5Tq9ZhKbPn", "name": "Android · Pixel 8" })));
        // It only fetches the token: nothing is adopted until sign_in.
        assert_eq!(core.session_state(), state);
        assert_eq!(core.settings().token, None);
    }

    #[test]
    fn exchange_errors_say_rejected_rate_limited_or_unreachable() {
        let rails = FakeRails::start();
        let (core, _dir) = core("exchange-errors");
        let go = |core: &JaitCore| core.exchange_pairing_code(rails.base_url().into(), "c".into(), "n".into());
        for (status, want) in [(401, "rejected"), (429, "limited"), (500, "unreachable")] {
            rails.on("POST", "/api/v1/device_tokens/exchange", move |_| Reply { status, body: json!({"error": "x"}) });
            let got = match go(&core) {
                Err(CoreError::Unauthorized) => "rejected",
                Err(CoreError::RateLimited) => "limited",
                Err(CoreError::Network(_)) => "unreachable",
                other => panic!("{other:?}"),
            };
            assert_eq!(got, want, "status {status}");
        }
        // A server that is not there is unreachable too.
        let dead = core.exchange_pairing_code("http://127.0.0.1:1".into(), "c".into(), "n".into());
        assert!(matches!(dead, Err(CoreError::Network(_))), "{dead:?}");
        assert!(matches!(core.exchange_pairing_code("nope".into(), "c".into(), "n".into()), Err(CoreError::InvalidBaseUrl(_))));
        assert!(matches!(go_blank(&core, &rails), Err(CoreError::MissingToken)));
    }

    /// A blank code can never be redeemed: refused before any request.
    fn go_blank(core: &JaitCore, rails: &FakeRails) -> Result<String, CoreError> {
        core.exchange_pairing_code(rails.base_url().into(), "  ".into(), "n".into())
    }
}
