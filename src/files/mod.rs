//! Files: local storage for Attachment bytes. No networking.
//!
//! Layout under the files root (injected by the host; the desktop resolves it
//! in `config::files_root` as `data_local_dir()/<APP_DIR>/files/`):
//! - `cache/`  downloaded blobs, tracked by the `file_cache` index and evicted
//!   least-recently-accessed first ([`cache`]).
//! - `outbox/` pending uploads. Never touched by cache eviction.

pub mod cache;
pub mod copy;
pub mod images;
pub mod drop;
pub mod inline;
pub mod intake;
pub mod lightbox;
pub mod open;
pub mod outbox;
pub mod paste;
pub mod validate;

use std::path::{Path, PathBuf};

/// Outbox folder under a files root. Eviction never touches it.
pub fn outbox_dir(root: &Path) -> PathBuf {
    root.join("outbox")
}
