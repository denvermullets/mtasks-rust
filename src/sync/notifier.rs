//! How sync-side code hands banners to whatever shows them.
//!
//! Sync decides *what* to announce; the app supplies a `Notifier` that
//! decides *how* (the desktop shows native macOS banners). Nothing here
//! knows about a UI toolkit.

use crate::db::notifications::Banner;

/// Something that can show banners for new Notifications.
pub trait Notifier {
    /// Show each banner. An empty list is a no-op.
    fn post(&self, banners: Vec<Banner>);
}
