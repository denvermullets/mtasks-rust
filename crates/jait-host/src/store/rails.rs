//! The Host's Rails registration (ADR 0012): the Rails Host id, the
//! `host`-scoped token and the Rails base URL. Set and cleared only through
//! the local socket; there is at most one registration.
//!
//! The token is a secret. [`Registration`]'s `Debug` redacts it, and nothing
//! here logs. The file lives in the 0700 data directory, so only the owning
//! user can read it. Never put a [`Registration`] (or its token) in an event
//! sent to a client; use [`Registration::public`] for anything outward.

use super::StoreError;
use rusqlite::{params, Connection};
use std::fmt;

pub(super) const MIGRATION_SQL: &str = "CREATE TABLE rails_registration (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    host_id TEXT NOT NULL,
    token TEXT NOT NULL,
    base_url TEXT NOT NULL
);";

/// What Rails gave this Host.
#[derive(Clone, PartialEq, Eq)]
pub struct Registration {
    pub host_id: String,
    pub token: String,
    pub base_url: String,
}

impl fmt::Debug for Registration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Registration")
            .field("host_id", &self.host_id)
            .field("token", &"<redacted>")
            .field("base_url", &self.base_url)
            .finish()
    }
}

/// The parts that are safe to show a client: no token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicRegistration {
    pub host_id: String,
    pub base_url: String,
}

impl Registration {
    pub fn public(&self) -> PublicRegistration {
        PublicRegistration { host_id: self.host_id.clone(), base_url: self.base_url.clone() }
    }
}

/// Store the registration, replacing any previous one.
pub fn set(conn: &Connection, reg: &Registration) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO rails_registration (singleton, host_id, token, base_url)
         VALUES (1, ?1, ?2, ?3)
         ON CONFLICT(singleton) DO UPDATE SET
           host_id = excluded.host_id, token = excluded.token, base_url = excluded.base_url",
        params![reg.host_id, reg.token, reg.base_url],
    )?;
    Ok(())
}

/// The current registration, if any.
pub fn get(conn: &Connection) -> Result<Option<Registration>, StoreError> {
    let mut stmt =
        conn.prepare("SELECT host_id, token, base_url FROM rails_registration WHERE singleton = 1")?;
    let mut rows = stmt.query_map([], |r| {
        Ok(Registration { host_id: r.get(0)?, token: r.get(1)?, base_url: r.get(2)? })
    })?;
    Ok(rows.next().transpose()?)
}

/// Forget the registration. Returns whether one existed.
pub fn clear(conn: &Connection) -> Result<bool, StoreError> {
    Ok(conn.execute("DELETE FROM rails_registration", [])? > 0)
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

    fn reg(token: &str) -> Registration {
        Registration {
            host_id: "host-1".into(),
            token: token.into(),
            base_url: "https://jait.example".into(),
        }
    }

    #[test]
    fn none_by_default() {
        assert_eq!(get(&conn()).unwrap(), None);
    }

    #[test]
    fn set_then_get_round_trips() {
        let c = conn();
        set(&c, &reg("s3cret")).unwrap();
        assert_eq!(get(&c).unwrap(), Some(reg("s3cret")));
    }

    #[test]
    fn set_replaces_the_previous_registration() {
        let c = conn();
        set(&c, &reg("one")).unwrap();
        set(&c, &Registration { host_id: "host-2".into(), ..reg("two") }).unwrap();
        let got = get(&c).unwrap().unwrap();
        assert_eq!((got.host_id.as_str(), got.token.as_str()), ("host-2", "two"));
        let n: i64 =
            c.query_row("SELECT COUNT(*) FROM rails_registration", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn clear_removes_it() {
        let c = conn();
        assert!(!clear(&c).unwrap());
        set(&c, &reg("x")).unwrap();
        assert!(clear(&c).unwrap());
        assert_eq!(get(&c).unwrap(), None);
        assert!(!clear(&c).unwrap());
    }

    #[test]
    fn debug_and_public_view_never_show_the_token() {
        let r = reg("TOKEN-VALUE");
        assert!(!format!("{r:?}").contains("TOKEN-VALUE"));
        assert!(!format!("{:?}", r.public()).contains("TOKEN-VALUE"));
        assert!(format!("{r:?}").contains("host-1"));
    }
}
