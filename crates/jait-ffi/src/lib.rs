//! The tracker core for mobile apps (ADR 0013): one object, [`JaitCore`], that
//! Kotlin (and later Swift) holds for the life of the app.
//!
//! This is the shared FFI surface and it grows screen by screen (ADR 0017).
//! Today: open at a path, take the Rails base URL and token. Sync, the change
//! callback and queries arrive in later tickets on this same object.

use std::path::Path;
use std::sync::{Arc, Mutex};

use jait_data::api::{ApiClient, ApiError};
use jait_data::Storage;

uniffi::setup_scaffolding!();

/// The Android-only migration list (numbers 2000+, ADR 0017). Empty until the
/// phone needs a table of its own; a fresh phone runs only the shared list.
const ANDROID_MIGRATIONS: &[jait_data::db::migrations::Migration] = &[];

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
}

/// What the core currently knows about the server. `None` until set.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreSettings {
    pub base_url: Option<String>,
    pub token: Option<String>,
}

/// The one object the app holds. It owns the tokio runtime that every later
/// async call, sync cycle and callback runs on.
#[derive(uniffi::Object)]
pub struct JaitCore {
    storage: Storage,
    runtime: tokio::runtime::Runtime,
    settings: Mutex<CoreSettings>,
}

#[uniffi::export]
// Used by the sync and query tickets that build on this object (JRAN-33/34).
#[allow(dead_code)]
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
        Ok(Arc::new(Self {
            storage,
            runtime,
            settings: Mutex::new(CoreSettings { base_url: None, token: None }),
        }))
    }

    /// Set the Rails base URL and the API token (the app keeps the token in the
    /// Keystore and hands it over each launch; the core holds it in memory only).
    pub fn set_credentials(&self, base_url: String, token: String) -> Result<(), CoreError> {
        let base_url = base_url.trim().trim_end_matches('/').to_string();
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            return Err(CoreError::InvalidBaseUrl(base_url));
        }
        let token = token.trim().to_string();
        if token.is_empty() {
            return Err(CoreError::MissingToken);
        }
        *self.settings.lock().unwrap() = CoreSettings { base_url: Some(base_url), token: Some(token) };
        Ok(())
    }

    /// The current settings, as last set.
    pub fn settings(&self) -> CoreSettings {
        self.settings.lock().unwrap().clone()
    }
}

// Used by the sync and query tickets that build on this object (JRAN-33/34).
#[allow(dead_code)]
impl JaitCore {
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

#[cfg(test)]
mod tests {
    use super::*;
    use jait_data::fake_rails::FakeRails;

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
}
