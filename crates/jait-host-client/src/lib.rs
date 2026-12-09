//! The UI-free client logic for the Terminal Host (ADR 0017's Terminal line),
//! carved out of the desktop's `host_client` in steps. Step 1: Pairing and the
//! Paired devices list. No Iced, no desktop-only deps, so it builds for Android.

pub mod devices;
pub mod pair;
