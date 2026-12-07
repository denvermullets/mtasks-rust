//! Paired devices (ADR 0010). One row per phone the user has approved.
//! Only the secret's hash is stored, never the secret. Times are Unix
//! seconds, supplied by the caller so the store stays clock-free.
//!
//! Re-pairing from the same Tailscale StableID replaces the old row. A
//! Tailscale login change voids every pairing: the caller detects it and
//! calls [`remove_all`].

use super::StoreError;
use rusqlite::{params, Connection, OptionalExtension};

pub(super) const MIGRATION_SQL: &str = "CREATE TABLE paired_devices (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    stable_id TEXT NOT NULL UNIQUE,
    login TEXT NOT NULL,
    secret_hash TEXT NOT NULL,
    paired_at INTEGER NOT NULL,
    last_seen INTEGER
);";

/// One paired device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedDevice {
    pub id: String,
    /// Display name (the Tailscale node name at pairing time).
    pub name: String,
    /// Tailscale StableID of the node.
    pub stable_id: String,
    /// Tailscale login the device belonged to when paired.
    pub login: String,
    /// Hash of the device secret; the secret itself is never stored.
    pub secret_hash: String,
    /// Unix seconds.
    pub paired_at: i64,
    /// Unix seconds of the last accepted connection.
    pub last_seen: Option<i64>,
}

const COLS: &str = "id, name, stable_id, login, secret_hash, paired_at, last_seen";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<PairedDevice> {
    Ok(PairedDevice {
        id: r.get(0)?,
        name: r.get(1)?,
        stable_id: r.get(2)?,
        login: r.get(3)?,
        secret_hash: r.get(4)?,
        paired_at: r.get(5)?,
        last_seen: r.get(6)?,
    })
}

/// Store a pairing. Any existing row with the same StableID (or the same
/// id) is replaced, in one transaction.
pub fn pair(conn: &Connection, device: &PairedDevice) -> Result<(), StoreError> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "DELETE FROM paired_devices WHERE stable_id = ?1 OR id = ?2",
        params![device.stable_id, device.id],
    )?;
    tx.execute(
        &format!("INSERT INTO paired_devices ({COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"),
        params![
            device.id,
            device.name,
            device.stable_id,
            device.login,
            device.secret_hash,
            device.paired_at,
            device.last_seen
        ],
    )?;
    tx.commit()?;
    Ok(())
}

/// All devices, oldest pairing first.
pub fn list(conn: &Connection) -> Result<Vec<PairedDevice>, StoreError> {
    let mut stmt =
        conn.prepare(&format!("SELECT {COLS} FROM paired_devices ORDER BY paired_at, id"))?;
    let rows = stmt.query_map([], row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<PairedDevice>, StoreError> {
    Ok(conn
        .query_row(&format!("SELECT {COLS} FROM paired_devices WHERE id = ?1"), [id], row)
        .optional()?)
}

pub fn find_by_stable_id(
    conn: &Connection,
    stable_id: &str,
) -> Result<Option<PairedDevice>, StoreError> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLS} FROM paired_devices WHERE stable_id = ?1"),
            [stable_id],
            row,
        )
        .optional()?)
}

/// Minimum seconds between two `last_seen` writes for one device.
pub const LAST_SEEN_INTERVAL_SECS: i64 = 60;

/// Record an accepted connection, writing at most once a minute per device
/// (call it per message if convenient). True when a write happened; false
/// when the id is unknown or the stored value is under a minute old.
pub fn touch_last_seen(conn: &Connection, id: &str, at: i64) -> Result<bool, StoreError> {
    let n = conn.execute(
        "UPDATE paired_devices SET last_seen = ?2
         WHERE id = ?1 AND (last_seen IS NULL OR ?2 - last_seen >= ?3)",
        params![id, at, LAST_SEEN_INTERVAL_SECS],
    )?;
    Ok(n > 0)
}

/// Hash a device secret for storage: lowercase hex SHA-256. The secret is a
/// high-entropy random token, so a fast unsalted hash is enough.
pub fn hash_secret(secret: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(secret.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

impl PairedDevice {
    /// Check a presented secret against the stored hash in constant time.
    pub fn secret_matches(&self, secret: &str) -> bool {
        use subtle::ConstantTimeEq;
        let presented = hash_secret(secret);
        presented.as_bytes().ct_eq(self.secret_hash.as_bytes()).into()
    }
}

/// Un-pair one device. False when the id is unknown.
pub fn remove(conn: &Connection, id: &str) -> Result<bool, StoreError> {
    Ok(conn.execute("DELETE FROM paired_devices WHERE id = ?1", [id])? > 0)
}

/// Void every pairing (Tailscale login change). Returns how many were removed.
pub fn remove_all(conn: &Connection) -> Result<usize, StoreError> {
    Ok(conn.execute("DELETE FROM paired_devices", [])?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::migrate;

    fn conn() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        migrate(&c).unwrap();
        c
    }

    fn dev(id: &str, stable: &str, at: i64) -> PairedDevice {
        PairedDevice {
            id: id.into(),
            name: format!("phone-{id}"),
            stable_id: stable.into(),
            login: "me@example.com".into(),
            secret_hash: format!("hash-{id}"),
            paired_at: at,
            last_seen: None,
        }
    }

    #[test]
    fn empty_by_default() {
        assert!(list(&conn()).unwrap().is_empty());
    }

    #[test]
    fn pair_then_read_back_every_field() {
        let c = conn();
        let d = PairedDevice { last_seen: Some(99), ..dev("a", "nS1", 10) };
        pair(&c, &d).unwrap();
        assert_eq!(get(&c, "a").unwrap(), Some(d.clone()));
        assert_eq!(find_by_stable_id(&c, "nS1").unwrap(), Some(d.clone()));
        assert_eq!(list(&c).unwrap(), vec![d]);
        assert_eq!(get(&c, "zz").unwrap(), None);
        assert_eq!(find_by_stable_id(&c, "zz").unwrap(), None);
    }

    #[test]
    fn list_is_oldest_first() {
        let c = conn();
        pair(&c, &dev("b", "s2", 20)).unwrap();
        pair(&c, &dev("a", "s1", 10)).unwrap();
        let ids: Vec<_> = list(&c).unwrap().into_iter().map(|d| d.id).collect();
        assert_eq!(ids, ["a", "b"]);
    }

    #[test]
    fn repair_from_same_stable_id_replaces_the_row() {
        let c = conn();
        pair(&c, &dev("old", "s1", 10)).unwrap();
        pair(&c, &dev("other", "s2", 11)).unwrap();
        pair(&c, &dev("new", "s1", 30)).unwrap();
        assert_eq!(list(&c).unwrap().len(), 2);
        assert_eq!(get(&c, "old").unwrap(), None);
        let found = find_by_stable_id(&c, "s1").unwrap().unwrap();
        assert_eq!(found.id, "new");
        assert_eq!(found.secret_hash, "hash-new");
    }

    #[test]
    fn touch_last_seen_updates_only_that_device() {
        let c = conn();
        pair(&c, &dev("a", "s1", 1)).unwrap();
        pair(&c, &dev("b", "s2", 2)).unwrap();
        assert!(touch_last_seen(&c, "a", 500).unwrap());
        assert!(!touch_last_seen(&c, "nope", 500).unwrap());
        assert_eq!(get(&c, "a").unwrap().unwrap().last_seen, Some(500));
        assert_eq!(get(&c, "b").unwrap().unwrap().last_seen, None);
    }

    #[test]
    fn last_seen_writes_at_most_once_a_minute() {
        let c = conn();
        pair(&c, &dev("a", "s1", 1)).unwrap();
        assert!(touch_last_seen(&c, "a", 1000).unwrap());
        assert!(!touch_last_seen(&c, "a", 1059).unwrap());
        assert_eq!(get(&c, "a").unwrap().unwrap().last_seen, Some(1000));
        assert!(touch_last_seen(&c, "a", 1060).unwrap());
        assert_eq!(get(&c, "a").unwrap().unwrap().last_seen, Some(1060));
    }

    #[test]
    fn secret_is_stored_as_hash_and_checked() {
        let c = conn();
        let d = PairedDevice { secret_hash: hash_secret("s3cret"), ..dev("a", "s1", 1) };
        pair(&c, &d).unwrap();
        let stored = get(&c, "a").unwrap().unwrap();
        assert_ne!(stored.secret_hash, "s3cret");
        assert_eq!(stored.secret_hash.len(), 64);
        assert!(stored.secret_matches("s3cret"));
        assert!(!stored.secret_matches("s3cret "));
        assert!(!stored.secret_matches(""));
        // Known SHA-256 vector.
        assert_eq!(
            hash_secret("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn remove_and_remove_all() {
        let c = conn();
        pair(&c, &dev("a", "s1", 1)).unwrap();
        pair(&c, &dev("b", "s2", 2)).unwrap();
        pair(&c, &dev("c", "s3", 3)).unwrap();
        assert!(remove(&c, "a").unwrap());
        assert!(!remove(&c, "a").unwrap());
        assert_eq!(remove_all(&c).unwrap(), 2);
        assert!(list(&c).unwrap().is_empty());
    }

    #[test]
    fn rows_survive_reopen() {
        let dir = crate::store::DataDir::at(
            std::env::temp_dir().join(format!("jait-host-devices-{}", std::process::id())),
        );
        let _ = std::fs::remove_dir_all(dir.path());
        let c = crate::store::open(&dir).unwrap();
        pair(&c, &dev("a", "s1", 1)).unwrap();
        drop(c);
        let c = crate::store::open(&dir).unwrap();
        assert_eq!(list(&c).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(dir.path());
    }
}
