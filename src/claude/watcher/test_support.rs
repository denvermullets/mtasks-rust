//! Fixtures for watcher and Usage tests: temp folders, a fake process table.
//! Nothing here touches the real `~/.claude` or the live app data folder.

use super::ProcessProbe;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// A temp folder removed on drop.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        let path = std::env::temp_dir().join(format!("jait-claude-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A fake process table: pid -> start time (epoch seconds).
#[derive(Default)]
pub struct FakeProcesses(Mutex<HashMap<i32, i64>>);

impl FakeProcesses {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn start(&self, pid: i32, started: i64) {
        self.0.lock().unwrap().insert(pid, started);
    }

    pub fn kill(&self, pid: i32) {
        self.0.lock().unwrap().remove(&pid);
    }
}

impl ProcessProbe for FakeProcesses {
    fn start_time(&self, pid: i32) -> Option<i64> {
        self.0.lock().unwrap().get(&pid).copied()
    }
}
