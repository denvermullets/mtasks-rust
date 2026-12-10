//! C8 (JRAN-177): what the phone tells the Host about what it is looking at
//! (ADR 0011): the one focused Terminal (clears Needs you) and the size each
//! attached Terminal would be drawn at. Built on `jait_host_client::report::Reporter`,
//! which sends only what changed; a fresh connection (`Up`) starts it over,
//! because the Host forgets a client's focus and sizes when its socket ends.

use std::collections::HashMap;
use std::sync::Mutex;

use jait_host_client::connection::Handle;
use jait_host_client::report::{Dims, Reporter, Wanted};

use crate::live::LiveEvent;
use crate::TermCore;

/// A Terminal on a paired Host.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TerminalRef {
    pub host_id: String,
    pub terminal_id: String,
}

struct Link {
    handle: Handle,
    reporter: Reporter,
}

#[derive(Default)]
struct Inner {
    sizes: HashMap<(String, String), Dims>,
    focus: Option<(String, String)>,
    links: HashMap<String, Link>,
}

#[derive(Default)]
pub(crate) struct ViewStore {
    inner: Mutex<Inner>,
}

impl Inner {
    fn wanted(&self, host_id: &str) -> Wanted {
        Wanted {
            sizes: self.sizes.iter().filter(|(k, _)| k.0 == host_id).map(|(k, d)| (k.1.clone(), *d)).collect(),
            holding: false,
            focus: self.focus.as_ref().filter(|f| f.0 == host_id).map(|f| f.1.clone()),
        }
    }

    /// Send whatever differs from what this Host was last told.
    fn push(&mut self, host_id: &str) {
        let want = self.wanted(host_id);
        if let Some(l) = self.links.get_mut(host_id) {
            for c in l.reporter.next(&want) {
                l.handle.call(c);
            }
        }
    }
}

impl ViewStore {
    pub(crate) fn on_live(&self, host_id: &str, ev: LiveEvent) {
        let mut inner = self.inner.lock().unwrap();
        match ev {
            LiveEvent::Up(handle) => {
                inner.links.insert(host_id.to_string(), Link { handle, reporter: Reporter::default() });
                inner.push(host_id);
            }
            LiveEvent::Down => {
                inner.links.remove(host_id);
            }
            _ => {}
        }
    }

    pub(crate) fn forget(&self, host_id: &str) {
        let mut inner = self.inner.lock().unwrap();
        inner.links.remove(host_id);
        inner.sizes.retain(|k, _| k.0 != host_id);
        if inner.focus.as_ref().is_some_and(|f| f.0 == host_id) {
            inner.focus = None;
        }
    }

    /// A Terminal was detached: its size is no longer reported.
    pub(crate) fn drop_terminal(&self, host_id: &str, terminal_id: &str) {
        let mut inner = self.inner.lock().unwrap();
        inner.sizes.remove(&(host_id.to_string(), terminal_id.to_string()));
        inner.push(host_id);
    }

    fn set_focus(&self, target: Option<(String, String)>) {
        let mut inner = self.inner.lock().unwrap();
        let old = std::mem::replace(&mut inner.focus, target.clone());
        for h in old.into_iter().chain(target).map(|t| t.0).collect::<std::collections::BTreeSet<_>>() {
            inner.push(&h);
        }
    }

    fn set_size(&self, host_id: &str, terminal_id: &str, dims: Dims) {
        let mut inner = self.inner.lock().unwrap();
        inner.sizes.insert((host_id.to_string(), terminal_id.to_string()), dims);
        inner.push(host_id);
    }
}

#[uniffi::export]
impl TermCore {
    /// "I am looking at this Terminal" (or, with `None`, at none). At most one
    /// Terminal is focused per phone: a new focus replaces the old one. Focusing
    /// clears Needs you for everyone. When nobody holds input the phone becomes
    /// the holder and the Terminal takes the reported size; a client that holds
    /// input keeps its size. Returns at once; if the Host is not connected the
    /// focus is sent when it is, and again after a reconnect. Pair it with
    /// `report_size` first: sizes are sent before focus.
    pub fn focus(&self, terminal: Option<TerminalRef>) -> Result<(), crate::TermError> {
        self.live()?;
        self.view.set_focus(terminal.map(|t| (t.host_id, t.terminal_id)));
        Ok(())
    }

    /// The size (cells, and one cell's pixels as `TermGrid.cell_width/height`)
    /// this phone would draw the Terminal at. Call it when the screen is laid
    /// out and again on rotation or a font change; unchanged sizes send
    /// nothing. The Host stores it; the Terminal follows it only while this
    /// phone holds input (or takes it by focusing a Terminal nobody holds).
    /// Stops being reported on `detach`. Returns at once.
    pub fn report_size(
        &self,
        host_id: String,
        terminal_id: String,
        cols: u16,
        rows: u16,
        cell_w: u16,
        cell_h: u16,
    ) -> Result<(), crate::TermError> {
        self.live()?;
        self.view.set_size(&host_id, &terminal_id, (cols, rows, cell_w, cell_h));
        Ok(())
    }
}
