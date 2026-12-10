//! Files: local storage for Attachment bytes. No networking.
//!
//! Layout under the files root (injected by the host through [`crate::Storage`]):
//! - `cache/`  downloaded blobs, tracked by the `file_cache` index and evicted
//!   least-recently-accessed first ([`cache`]).
//! - `outbox/` pending uploads. Never touched by cache eviction.

pub mod cache;
pub mod outbox;
pub mod validate;

use std::path::{Path, PathBuf};

/// Outbox folder under a files root. Eviction never touches it.
pub fn outbox_dir(root: &Path) -> PathBuf {
    root.join("outbox")
}
