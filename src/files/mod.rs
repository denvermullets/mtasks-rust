//! Files: local storage for Attachment bytes. No networking.
//!
//! Layout under the files root (injected by the host; the desktop resolves it
//! in `config::files_root` as `data_local_dir()/<APP_DIR>/files/`):
//! - `cache/`  downloaded blobs, tracked by the `file_cache` index and evicted
//!   least-recently-accessed first ([`cache`]).
//! - `outbox/` pending uploads. Never touched by cache eviction.

pub mod copy;
pub mod images;
pub mod drop;
pub mod inline;
pub mod intake;
pub mod lightbox;
pub mod open;
pub mod paste;

pub use jait_data::files::{cache, outbox, outbox_dir, validate};
