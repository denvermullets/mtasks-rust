//! The resume points the next `hello` carries (JRST-821). The app writes them
//! when the link drops (it owns the mirrors); the connection task reads them
//! when it says hello. A process-wide cell, so the task needs no app state.

use std::collections::BTreeMap;
use std::sync::Mutex;

static POINTS: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());

pub fn publish(points: BTreeMap<String, u64>) {
    if let Ok(mut p) = POINTS.lock() {
        *p = points;
    }
}

pub fn current() -> BTreeMap<String, u64> {
    POINTS.lock().map(|p| p.clone()).unwrap_or_default()
}
