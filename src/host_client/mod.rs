//! The app's client for the Terminal Host (ADR 0008). The Host always runs:
//! one `Subscription::run(stream)` owns the whole connection on a tokio task
//! (never the UI thread). When none is listening it starts the Host (the Login
//! Item, or the app's own child, see `login_item::startup`), connects, says
//! `hello` as the desktop client, then sleeps on the socket and its call
//! channel. Nothing wakes the UI except a real Host message.
//!
//! The app gets `Event::Connected(Handle)` once; `Handle::call` sends a
//! request, and its `Response` (and every Host event) come back as `Event`s.
//!
//! `HostState` (link + roster) is what the app keeps. A dead connection ends
//! the task (Host-down); Retry bumps `HostState::attempt`, the subscription's
//! identity, so iced starts a fresh task. No timers, no polling.

pub mod background;
mod connection;
pub mod crash_loop;
pub mod ended;
pub mod foreground;
pub mod git;
pub mod import;
mod link;
pub mod quit;
pub mod rails;
pub mod login_item;
mod spawn;
pub mod theme;
pub mod version;
pub mod update;

// Moved to crates/jait-host-client (JRAN-144, JRAN-149); re-exported so paths stay put.
pub use jait_host_client::connection::{Event, Handle};
pub use jait_host_client::{approve, attach, devices, holder, pair, report, resume, roster, tabs, terminals};
pub use connection::stream;
pub use spawn::{owns_host, stop_owned, wait_until_gone};
pub use link::{Answer, HostState, Link, Pending, TabRequest};
