//! The paired Hosts: a small JSON file (`term-hosts.json`) in the data dir.
//! It holds names and times only. The device secret is never here; it lives in
//! the Kotlin [`SecretStore`](crate::SecretStore), keyed by `host_id`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::TermError;

const FILE: &str = "term-hosts.json";

/// One paired Mac.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct PairedHost {
    /// The Host's id (also the secret-store key).
    pub host_id: String,
    /// The Mac's computer name, from the Pair a phone QR.
    pub name: String,
    /// Its tailnet name (address) the phone dials.
    pub tailnet_name: String,
    /// Unix seconds the pairing was approved.
    pub paired_at: i64,
    /// Unix seconds of the last successful connection, `None` if never.
    pub last_connected: Option<i64>,
}

pub(crate) struct HostBook {
    path: PathBuf,
    hosts: Vec<PairedHost>,
}

impl HostBook {
    /// Read the list; a missing file is an empty list.
    pub(crate) fn open(dir: &Path) -> Result<Self, TermError> {
        let path = dir.join(FILE);
        let hosts = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| TermError::Storage(format!("{FILE}: {e}")))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(TermError::Storage(e.to_string())),
        };
        Ok(Self { path, hosts })
    }

    pub(crate) fn list(&self) -> Vec<PairedHost> {
        self.hosts.clone()
    }

    /// Add `host`, replacing any entry for the same Host (same `host_id` or the
    /// same tailnet name), and save. On a save failure the list is unchanged.
    pub(crate) fn replace(&mut self, host: PairedHost) -> Result<(), TermError> {
        let before = self.hosts.clone();
        self.hosts.retain(|h| h.host_id != host.host_id && h.tailnet_name != host.tailnet_name);
        self.hosts.push(host);
        if let Err(e) = self.save() {
            self.hosts = before;
            return Err(e);
        }
        Ok(())
    }

    /// Write the list (temp file then rename, so a crash never leaves half a file).
    fn save(&self) -> Result<(), TermError> {
        let tmp = self.path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(&self.hosts).map_err(|e| TermError::Storage(e.to_string()))?;
        std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, &self.path)).map_err(|e| TermError::Storage(e.to_string()))
    }
}
