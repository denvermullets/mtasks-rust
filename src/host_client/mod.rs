//! The app's client for the Terminal Host (ADR 0008), behind a dev-only switch.
//!
//! Switch: `JAIT_DEV_HOST=1` in a debug build (`cfg(debug_assertions)`); off by
//! default, and always off in release builds, where the Host data directory
//! would be the installed Host's. While on, one `Subscription::run(stream)`
//! owns the whole connection on a tokio task (never the UI thread): it starts a
//! dev Host child from the build output if none is listening, connects, says
//! `hello` as the desktop client, then sleeps on the socket and its call
//! channel. Nothing wakes the UI except a real Host message.
//!
//! The app gets `Event::Connected(Handle)` once; `Handle::call` sends a
//! request, and its `Response` (and every Host event) come back as `Event`s.
//!
//! `HostState` (link + roster) is what the app keeps. A dead connection ends
//! the task (Host-down); Retry bumps `HostState::attempt`, the subscription's
//! identity, so iced starts a fresh task. No timers, no polling.

pub mod attach;
pub mod background;
mod connection;
pub mod crash_loop;
pub mod devices;
pub mod ended;
pub mod foreground;
pub mod git;
pub mod holder;
pub mod import;
pub mod pair;
mod link;
pub mod quit;
pub mod report;
pub mod resume;
pub mod roster;
pub mod login_item;
mod spawn;
pub mod tabs;
pub mod terminals;
pub mod theme;
pub mod version;
pub mod update;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use jait_proto::control::{Call, Event as HostEvent, Request, RequestId, Response};
use tokio::sync::mpsc;

pub use connection::stream;
pub use spawn::{owns_host, stop_owned, wait_until_gone};
#[allow(unused_imports)]
pub use link::{Answer, Banner, HostState, Link, Pending};
#[allow(unused_imports)]
pub use roster::{Applied, HostRoster};

/// Whether the dev switch is on for this process.
pub fn enabled() -> bool {
    cfg!(debug_assertions) && is_on(std::env::var("JAIT_DEV_HOST").ok().as_deref())
}

/// Whether the app runs the connection task: the dev switch, or a bundled
/// build whose user answered the question (Login Item, or "Not now" child).
pub fn wanted(answer: login_item::Answer) -> bool {
    enabled() || login_item::when_absent(login_item::startup_now(answer)).is_some()
}

fn is_on(value: Option<&str>) -> bool {
    matches!(value, Some("1" | "true" | "on" | "yes"))
}

/// What the connection task tells the app.
#[derive(Debug, Clone)]
pub enum Event {
    /// `hello` was accepted. Keep the handle to send calls.
    Connected(Handle),
    /// The answer to a call made through [`Handle::call`].
    Response(Response),
    /// A Host-pushed event (roster, notify, ...).
    Host(HostEvent),
    /// Terminal stream frames (binary WebSocket messages), batched: everything
    /// that was already waiting on the socket arrives as one event.
    Binary(Vec<Vec<u8>>),
    /// The Host could not be started or reached.
    Failed(String),
    /// The Host answered `hello` with a refusal (JRST-843): `host` is its
    /// protocol version, `reason` its words.
    Refused { host: jait_proto::hello::ProtocolVersion, reason: String },
    /// The connection closed after it was up.
    Disconnected,
}

/// Sends calls to the Host. Cheap to clone; sending never blocks.
#[derive(Debug, Clone)]
pub struct Handle {
    tx: mpsc::UnboundedSender<Request>,
    next_id: Arc<AtomicU64>,
}

impl Handle {
    fn new(tx: mpsc::UnboundedSender<Request>) -> Handle {
        Handle { tx, next_id: Arc::new(AtomicU64::new(1)) }
    }

    /// Queue a call; its `Response` arrives as `Event::Response` with this id.
    pub fn call(&self, call: Call) -> RequestId {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.tx.send(Request::new(id, call));
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_is_off_unless_set() {
        assert!(!is_on(None));
        assert!(!is_on(Some("")));
        assert!(!is_on(Some("0")));
        assert!(is_on(Some("1")));
    }
}
