//! JAIT shared data layer (ADR 0017, step 3): the SQLite store, the Rails API
//! client, the sync engine and the migration runner. No Iced. The app hands in
//! where its data lives ([`Storage`]); nothing here looks up a path.

pub mod api;
pub mod db;
#[cfg(feature = "fake-rails")]
pub mod fake_cable;
#[cfg(feature = "fake-rails")]
pub mod fake_rails;
pub mod files;
pub mod live;
pub mod storage;
pub mod sidebar_layout;
pub mod sync;

pub use storage::Storage;

/// Client for the `--ignored` live checks against a local Rails: base URL from
/// `JAIT_API_BASE_URL` (default `http://localhost:3005`), token from `JAIT_API_TOKEN`.
#[cfg(test)]
pub(crate) fn live_client() -> api::ApiClient {
    let base = std::env::var("JAIT_API_BASE_URL").unwrap_or_else(|_| "http://localhost:3005".into());
    let token = std::env::var("JAIT_API_TOKEN").expect("JAIT_API_TOKEN for live checks");
    api::ApiClient::new(base, token).unwrap()
}
