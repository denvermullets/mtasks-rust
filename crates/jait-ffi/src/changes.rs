//! The change-event callback: which entities changed, so the app can re-run the
//! screen queries they feed. Detection is by row version (`id` + `updated_at`)
//! diffed around each sync cycle; local commands name what they touched.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use rusqlite::Connection;

/// The kinds of entity a change event can name. One per synced table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, uniffi::Enum)]
pub enum EntityKind {
    Team,
    Lane,
    Issue,
    Project,
    Label,
    Member,
    Comment,
    Notification,
}

impl EntityKind {
    pub(crate) const ALL: [EntityKind; 8] = [
        EntityKind::Team,
        EntityKind::Lane,
        EntityKind::Issue,
        EntityKind::Project,
        EntityKind::Label,
        EntityKind::Member,
        EntityKind::Comment,
        EntityKind::Notification,
    ];

    fn table(self) -> &'static str {
        match self {
            EntityKind::Team => "teams",
            EntityKind::Lane => "lanes",
            EntityKind::Issue => "issues",
            EntityKind::Project => "projects",
            EntityKind::Label => "labels",
            EntityKind::Member => "members",
            EntityKind::Comment => "comments",
            EntityKind::Notification => "notifications",
        }
    }
}

/// Entities of one kind that were added, edited or removed. `ids` are the local
/// row ids (the same ids the screen queries return), sorted.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EntityChange {
    pub kind: EntityKind,
    pub ids: Vec<String>,
}

/// Registered by the app with `JaitCore::set_change_listener`.
///
/// THREADING: `on_changes` is always called from one dedicated native thread
/// named `jait-events`, one call at a time, in order. It is never the main
/// thread and never the thread of the command that caused the change. In Kotlin
/// the call arrives on a JNA-attached background thread (`Thread-N`, device
/// spike C1): hop off it (push into a `SharedFlow`) before touching UI, and
/// return quickly. Do not call back into a blocking core method from it.
#[uniffi::export(with_foreign)]
pub trait ChangeListener: Send + Sync {
    fn on_changes(&self, changes: Vec<EntityChange>);
}

pub(crate) type ListenerSlot = Arc<Mutex<Option<Arc<dyn ChangeListener>>>>;

/// Where change events are queued for the `jait-events` thread.
#[derive(Clone)]
pub(crate) struct Emitter {
    tx: Sender<Vec<EntityChange>>,
}

impl Emitter {
    pub(crate) fn emit(&self, changes: Vec<EntityChange>) {
        if !changes.is_empty() {
            let _ = self.tx.send(changes);
        }
    }
}

/// Start the delivery thread. It ends when every [`Emitter`] is dropped.
pub(crate) fn start_dispatcher(listener: ListenerSlot) -> std::io::Result<Emitter> {
    let (tx, rx): (_, Receiver<Vec<EntityChange>>) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("jait-events".into()).spawn(move || {
        while let Ok(changes) = rx.recv() {
            let current = listener.lock().unwrap().clone();
            if let Some(l) = current {
                l.on_changes(changes);
            }
        }
    })?;
    Ok(Emitter { tx })
}

/// Row versions of every tracked table, taken before and after a cycle.
#[derive(Default)]
pub(crate) struct Snapshot(BTreeMap<EntityKind, BTreeMap<String, String>>);

impl Snapshot {
    pub(crate) fn take(conn: &Connection) -> Snapshot {
        let mut out = BTreeMap::new();
        for kind in EntityKind::ALL {
            let sql = format!("SELECT id, updated_at FROM {}", kind.table());
            let Ok(mut stmt) = conn.prepare(&sql) else { continue };
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)));
            if let Ok(rows) = rows {
                out.insert(kind, rows.flatten().collect());
            }
        }
        Snapshot(out)
    }

    /// What differs between `self` (before) and `after`: added, edited, removed.
    pub(crate) fn changes_to(&self, after: &Snapshot) -> Vec<EntityChange> {
        let empty = BTreeMap::new();
        let mut out = Vec::new();
        for kind in EntityKind::ALL {
            let before = self.0.get(&kind).unwrap_or(&empty);
            let now = after.0.get(&kind).unwrap_or(&empty);
            let mut ids: BTreeSet<&String> = BTreeSet::new();
            for (id, v) in now {
                if before.get(id) != Some(v) {
                    ids.insert(id);
                }
            }
            ids.extend(before.keys().filter(|id| !now.contains_key(*id)));
            if !ids.is_empty() {
                out.push(EntityChange { kind, ids: ids.into_iter().cloned().collect() });
            }
        }
        out
    }
}
