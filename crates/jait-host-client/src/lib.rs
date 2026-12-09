//! The UI-free client logic for the Terminal Host (ADR 0017's Terminal line),
//! carved out of the desktop's `host_client` in steps. Step 1: Pairing and the
//! Paired devices list. Step 2: the roster, Tab list, Terminals and Input holder. No Iced, no desktop-only deps, so it builds for Android.

pub mod devices;
pub mod holder;
pub mod pair;
pub mod roster;
pub mod tabs;
pub mod terminals;
