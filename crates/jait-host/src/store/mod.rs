//! The Host's own SQLite file (ADR 0007). It lives in the Host's data
//! directory and is never `jait.db`. Later tickets add `terminals`, `tabs`,
//! `devices` and `rails` submodules, each with its own migration.
//!
//! Data directory (see [`DataDir::resolve`]):
//! - test override: `$MTASKS_TEST_DATA_DIR/host`;
//! - dev build (debug assertions on): `<data_local_dir>/mtasks-rusty-host`;
//! - installed build: `<data_local_dir>/JAIT-Host`.
//!
//! The app's own data dir is `<data_local_dir>/{mtasks-rusty|JAIT}`, so the
//! Host directories never overlap with it.

pub mod devices;
pub mod rails;
pub mod runs;
pub mod tabs;
pub mod terminals;

use rusqlite::Connection;
use std::fmt;
use std::path::{Path, PathBuf};

/// Env var the tests set (shared with the app). The Host uses its `host`
/// subdirectory so it never collides with the app's test `jait.db`.
pub const TEST_DATA_DIR_ENV: &str = "MTASKS_TEST_DATA_DIR";
const INSTALLED_DIR: &str = "JAIT-Host";
const DEV_DIR: &str = "mtasks-rusty-host";
const DB_FILE: &str = "host.db";
const SOCKET_FILE: &str = "host.sock";
/// Unix socket paths must fit in `sun_path` (104 bytes on macOS, with the NUL).
const MAX_SOCKET_PATH: usize = 100;

/// Where a Host keeps its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataDir(PathBuf);

impl DataDir {
    /// The directory this process's Host uses: the test override when
    /// `MTASKS_TEST_DATA_DIR` is set, else dev or installed by build profile.
    pub fn resolve() -> DataDir {
        let override_dir = std::env::var_os(TEST_DATA_DIR_ENV).map(PathBuf::from);
        let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
        DataDir(resolve_path(override_dir, base, cfg!(debug_assertions)))
    }

    /// An explicit directory (tests with a temp dir, or a Host started with
    /// a chosen location).
    pub fn at(path: impl Into<PathBuf>) -> DataDir {
        DataDir(path.into())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn db_path(&self) -> PathBuf {
        self.0.join(DB_FILE)
    }

    /// The socket for this data directory. Different directories always give
    /// different paths, so a dev Host and the installed Host never collide.
    /// Normally `<dir>/host.sock`; when that is too long for a Unix socket,
    /// `/tmp/jait-host-<hash of dir>.sock`.
    pub fn socket_path(&self) -> PathBuf {
        let direct = self.0.join(SOCKET_FILE);
        if direct.as_os_str().len() <= MAX_SOCKET_PATH {
            return direct;
        }
        PathBuf::from("/tmp").join(format!(
            "jait-host-{:016x}.sock",
            fnv1a(self.0.as_os_str().as_encoded_bytes())
        ))
    }

    /// Create the directory (mode 0700) if missing.
    pub fn create(&self) -> Result<(), StoreError> {
        std::fs::create_dir_all(&self.0)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
}

fn resolve_path(override_dir: Option<PathBuf>, data_local: PathBuf, dev: bool) -> PathBuf {
    match override_dir {
        Some(dir) => dir.join("host"),
        None if dev => data_local.join(DEV_DIR),
        None => data_local.join(INSTALLED_DIR),
    }
}

/// FNV-1a: stable across Rust versions (socket paths must agree between the
/// app and the Host).
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(0xcbf29ce484222325, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
}

#[derive(Debug)]
pub enum StoreError {
    Io(std::io::Error),
    Sqlite(rusqlite::Error),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Io(e) => write!(f, "host data directory: {e}"),
            StoreError::Sqlite(e) => write!(f, "host database: {e}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        StoreError::Io(e)
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Sqlite(e)
    }
}

struct Migration {
    version: u32,
    name: &'static str,
    up: &'static str,
}

/// Append new migrations here with the next free version (strictly
/// increasing; never edit an applied one). Submodules may export their SQL
/// as a `pub(super) const` and be referenced from an entry.
const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "host_meta",
        up: "CREATE TABLE host_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    },
    Migration { version: 2, name: "terminal_records", up: terminals::MIGRATION_SQL },
    Migration { version: 3, name: "tabs", up: tabs::MIGRATION_SQL },
    Migration { version: 4, name: "paired_devices", up: devices::MIGRATION_SQL },
    Migration { version: 5, name: "rails_registration", up: rails::MIGRATION_SQL },
    Migration { version: 6, name: "terminal_runs", up: runs::MIGRATION_SQL },
    Migration { version: 7, name: "tab_cwd", up: tabs::CWD_MIGRATION_SQL },
];

/// Open (creating the directory and file) and migrate the Host database.
pub fn open(dir: &DataDir) -> Result<Connection, StoreError> {
    dir.create()?;
    let conn = Connection::open(dir.db_path())?;
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;
    migrate(&conn)?;
    Ok(conn)
}

/// Apply pending migrations, each in its own transaction. Safe to call twice.
pub fn migrate(conn: &Connection) -> Result<(), StoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );",
    )?;
    for m in MIGRATIONS {
        let done: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE version = ?1)",
            [m.version],
            |r| r.get(0),
        )?;
        if done {
            continue;
        }
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(m.up)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, name) VALUES (?1, ?2)",
            rusqlite::params![m.version, m.name],
        )?;
        tx.commit()?;
    }
    Ok(())
}

/// Versions applied so far, ascending.
pub fn applied_versions(conn: &Connection) -> Result<Vec<u32>, StoreError> {
    let mut stmt = conn.prepare("SELECT version FROM schema_migrations ORDER BY version")?;
    let rows = stmt.query_map([], |r| r.get::<_, u32>(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("jait-host-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn installed_dev_and_test_dirs_differ() {
        let base = PathBuf::from("/data");
        let installed = resolve_path(None, base.clone(), false);
        let dev = resolve_path(None, base.clone(), true);
        let test = resolve_path(Some(PathBuf::from("/scratch")), base.clone(), false);
        assert_ne!(installed, dev);
        assert_ne!(installed, test);
        assert_ne!(dev, test);
        assert_eq!(test, PathBuf::from("/scratch/host"));
        // Neither collides with the app's own directories.
        assert_ne!(installed, base.join("JAIT"));
        assert_ne!(dev, base.join("mtasks-rusty"));
    }

    #[test]
    fn socket_paths_differ_per_dir_and_fit() {
        let a = DataDir::at("/data/JAIT-Host");
        let b = DataDir::at("/data/mtasks-rusty-host");
        assert_ne!(a.socket_path(), b.socket_path());
        let long = DataDir::at(format!("/{}", "x".repeat(150)));
        let long2 = DataDir::at(format!("/{}", "y".repeat(150)));
        assert!(long.socket_path().as_os_str().len() <= MAX_SOCKET_PATH);
        assert_ne!(long.socket_path(), long2.socket_path());
        assert_eq!(long.socket_path(), long.socket_path());
    }

    #[test]
    fn open_creates_file_and_migrates_twice_as_noop() {
        let dir = DataDir::at(temp("open"));
        let conn = open(&dir).unwrap();
        assert!(dir.db_path().exists());
        assert_ne!(dir.db_path().file_name().unwrap(), "jait.db");
        let first = applied_versions(&conn).unwrap();
        assert_eq!(first, vec![1, 2, 3, 4, 5, 6, 7]);
        migrate(&conn).unwrap();
        assert_eq!(applied_versions(&conn).unwrap(), first);
        drop(conn);
        let conn = open(&dir).unwrap();
        assert_eq!(applied_versions(&conn).unwrap(), first);
        let _ = std::fs::remove_dir_all(dir.path());
    }

    #[cfg(unix)]
    #[test]
    fn directory_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = DataDir::at(temp("perm"));
        open(&dir).unwrap();
        let mode = std::fs::metadata(dir.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        let _ = std::fs::remove_dir_all(dir.path());
    }
}
