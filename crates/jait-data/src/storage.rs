//! Where one app's data lives. The app builds a [`Storage`] at its edge (the
//! desktop from `dirs`, Android from the app's files dir) and hands it to the
//! sync entry points; the data layer never looks a path up itself.

use std::future::Future;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::db::{connection, migrations::Migration};

/// The database file, the Files root (file cache and upload outbox live under
/// it) and the migration list the app adds to the shared one.
#[derive(Debug, Clone)]
pub struct Storage {
    db_path: PathBuf,
    files_root: PathBuf,
    migrations: &'static [Migration],
}

impl Storage {
    pub fn new(
        db_path: impl Into<PathBuf>,
        files_root: impl Into<PathBuf>,
        migrations: &'static [Migration],
    ) -> Self {
        Self {
            db_path: db_path.into(),
            files_root: files_root.into(),
            migrations,
        }
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn files_root(&self) -> &Path {
        &self.files_root
    }

    /// The upload outbox under the Files root.
    pub fn outbox_root(&self) -> PathBuf {
        crate::files::outbox_dir(&self.files_root)
    }

    /// Open (creating and migrating) the database. Short-lived: callers open
    /// per step and drop, never holding a connection across an `.await`.
    pub fn open(&self) -> rusqlite::Result<Connection> {
        connection::open_at(&self.db_path, self.migrations)
    }

    /// Run `fut` with this storage as the one the sync code's `open()` uses.
    /// The sync steps are plain functions that open their own short-lived
    /// connection; the scope is how they find the database without every one
    /// of them taking a parameter. It follows the task across threads.
    pub(crate) async fn scope<F: Future>(&self, fut: F) -> F::Output {
        CURRENT.scope(self.clone(), fut).await
    }

    /// The storage of the enclosing [`Storage::scope`].
    pub(crate) fn current() -> Option<Storage> {
        CURRENT.try_with(Clone::clone).ok()
    }
}

tokio::task_local! {
    static CURRENT: Storage;
}
