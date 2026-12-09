//! The change callback: the roster or the Host list changed, so re-run the
//! queries. Same delivery as `jait-ffi`'s `ChangeListener`: one dedicated thread.

use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

/// What changed. Coarse on purpose: the app re-runs the query it shows.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TermChange {
    /// The paired Host list (or a Host's name or last-connected time).
    Hosts,
    /// A Host's roster of Terminals and desktop Tabs.
    Roster,
    /// A Host's connection state changed (`host_connections()`).
    Connection,
    /// An attached Terminal's screen changed (C7). Coalesced: one is sent, then
    /// no more for that Terminal until `grid()` is read again. Also re-read the
    /// grid on `Roster` (the Input holder lives there).
    Screen { host_id: String, terminal_id: String },
}

/// Registered by the app with `TermCore::set_listener`.
///
/// THREADING: `on_changes` is always called from one dedicated native thread
/// named `jait-term-events`, one call at a time, in order. It is never the main
/// thread and never the thread of the command that caused the change. In Kotlin
/// the call arrives on a JNA-attached background thread: hop off it (push into
/// a `SharedFlow`) before touching UI, and return quickly. Do not call back into
/// a blocking core method from it.
#[uniffi::export(with_foreign)]
pub trait TermListener: Send + Sync {
    fn on_changes(&self, changes: Vec<TermChange>);
}

pub(crate) type ListenerSlot = Arc<Mutex<Option<Arc<dyn TermListener>>>>;

#[derive(Clone)]
pub(crate) struct Emitter {
    tx: Sender<Vec<TermChange>>,
}

impl Emitter {
    pub(crate) fn emit(&self, changes: Vec<TermChange>) {
        if !changes.is_empty() {
            let _ = self.tx.send(changes);
        }
    }
}

/// Start the delivery thread. It ends when every [`Emitter`] is dropped.
pub(crate) fn start_dispatcher(listener: ListenerSlot) -> std::io::Result<Emitter> {
    let (tx, rx): (_, Receiver<Vec<TermChange>>) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("jait-term-events".into()).spawn(move || {
        while let Ok(changes) = rx.recv() {
            let current = listener.lock().unwrap().clone();
            if let Some(l) = current {
                l.on_changes(changes);
            }
        }
    })?;
    Ok(Emitter { tx })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct Collect(Mutex<Sender<(Option<String>, Vec<TermChange>)>>);
    impl TermListener for Collect {
        fn on_changes(&self, changes: Vec<TermChange>) {
            let name = std::thread::current().name().map(String::from);
            let _ = self.0.lock().unwrap().send((name, changes));
        }
    }

    #[test]
    fn changes_arrive_on_the_documented_thread() {
        let (tx, rx) = std::sync::mpsc::channel();
        let slot: ListenerSlot = Arc::new(Mutex::new(Some(Arc::new(Collect(Mutex::new(tx))))));
        let emitter = start_dispatcher(slot).unwrap();
        emitter.emit(vec![TermChange::Hosts]);
        let (name, changes) = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(name.as_deref(), Some("jait-term-events"));
        assert_eq!(changes, [TermChange::Hosts]);
    }
}
