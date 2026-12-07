//! The Terminal Host library: everything `jait-host` does, so it can be tested
//! without spawning the binary. No Iced dependency.

pub mod store;

/// The Host's version, equal to the app version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
