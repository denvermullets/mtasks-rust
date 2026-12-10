//! What Rails last heard from each of the user's Hosts (C18, ADR 0012, ADR 0015).
//! The phone still knows something about a Mac it can't reach: asleep, offline,
//! which Terminals Need you. A live answer from the Host always wins over this;
//! merging is the caller's job.
//!
//! `GET /api/v1/hosts` with the user token, honouring the ETag. The last result
//! is held in memory only: a restart starts with "nothing heard" until the first
//! refresh.

use std::sync::Mutex;

use jait_data::api::hosts::{self, HostDto};
use jait_data::api::{ApiClient, ApiError, Conditional};

use crate::{CoreError, CoreSettings, JaitCore};

/// A Host's status as Rails reports it (silent for 25 min is already `Offline`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RailsHostStatus {
    /// The Host reported recently.
    Online,
    /// The Mac went to sleep.
    Asleep,
    /// The Host quit, or went silent for 25 minutes.
    Offline,
}

/// A Terminal's state in the Host's last report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RailsTerminalState {
    NeedsYou,
    Working,
    Idle,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RailsTerminal {
    pub id: String,
    pub state: RailsTerminalState,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RailsHost {
    /// The Host's Rails id; what the Host reports as its `host_id`.
    pub host_id: String,
    pub status: RailsHostStatus,
    /// When Rails last heard from the Host (ISO 8601), if ever.
    pub reported_at: Option<String>,
    /// The Host protocol version it last reported.
    pub protocol_version: Option<i64>,
    pub terminals: Vec<RailsTerminal>,
}

impl RailsHost {
    fn from_dto(d: HostDto) -> Self {
        let status = match d.status.as_str() {
            "online" => RailsHostStatus::Online,
            "asleep" => RailsHostStatus::Asleep,
            _ => RailsHostStatus::Offline,
        };
        let terminals = d
            .terminals
            .into_iter()
            .map(|t| RailsTerminal {
                state: match t.state.as_str() {
                    "needs_you" | "needs-you" | "needs" => RailsTerminalState::NeedsYou,
                    "working" => RailsTerminalState::Working,
                    "stopped" => RailsTerminalState::Stopped,
                    _ => RailsTerminalState::Idle,
                },
                id: t.id,
            })
            .collect();
        Self { host_id: d.host_id, status, protocol_version: d.protocol_version, reported_at: d.reported_at, terminals }
    }
}

/// The ETag and rows of the last 200.
#[derive(Default)]
pub(crate) struct HostsCache(Mutex<Last>);

#[derive(Default)]
struct Last {
    etag: Option<String>,
    hosts: Vec<RailsHost>,
}

impl JaitCore {
    /// Fetch the Hosts (conditionally) and return the current rows. Shared by
    /// the one-shot refresh and the Live connection's reconnect (L4).
    pub(crate) async fn refresh_rails_hosts_async(&self) -> Result<Vec<RailsHost>, CoreError> {
        refresh(&self.settings, &self.rails_hosts).await
    }
}

/// The fetch behind `refresh_rails_hosts_async`, free of `&JaitCore` so the
/// Live connection's worker task can run it.
pub(crate) async fn refresh(settings: &Mutex<CoreSettings>, cache: &HostsCache) -> Result<Vec<RailsHost>, CoreError> {
    let (base_url, token) = {
        let s = settings.lock().unwrap();
        (s.base_url.clone(), s.token.clone())
    };
    let client = match (base_url, token) {
        (Some(b), Some(t)) => ApiClient::new(b, t).map_err(|e| CoreError::Setup(e.to_string()))?,
        _ => return Err(CoreError::Unauthorized),
    };
    let etag = cache.0.lock().unwrap().etag.clone();
    match hosts::list_conditional(&client, etag.as_deref()).await {
        Ok(Conditional::NotModified) => Ok(cache.0.lock().unwrap().hosts.clone()),
        Ok(Conditional::Modified { data, etag }) => {
            let rows: Vec<RailsHost> = data.into_iter().map(RailsHost::from_dto).collect();
            let mut last = cache.0.lock().unwrap();
            last.etag = etag;
            last.hosts = rows.clone();
            Ok(rows)
        }
        Err(ApiError::Unauthorized(_)) | Err(ApiError::MissingToken) => Err(CoreError::Unauthorized),
        Err(e) => Err(CoreError::Network(e.to_string())),
    }
}

#[uniffi::export]
impl JaitCore {
    /// What Rails last told this phone about the user's Hosts, from the last
    /// successful `refresh_rails_hosts`. Empty before the first one. In-memory,
    /// no I/O.
    pub fn rails_hosts(&self) -> Vec<RailsHost> {
        self.rails_hosts.0.lock().unwrap().hosts.clone()
    }

    /// One `GET /api/v1/hosts` (sends the stored ETag; a 304 keeps the rows) and
    /// returns the current rows. For the phone's 30 s foreground poll while a
    /// Host is unreachable. Blocks on the network: call it off the main thread,
    /// never from a callback. Errors: `Unauthorized` (no credentials, or a 401),
    /// `Network` (the previous rows stay).
    pub fn refresh_rails_hosts(&self) -> Result<Vec<RailsHost>, CoreError> {
        self.runtime().block_on(self.refresh_rails_hosts_async())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jait_data::fake_rails::{FakeRails, Reply};
    use serde_json::json;

    fn core(rails: &FakeRails, tag: &str) -> std::sync::Arc<JaitCore> {
        let dir = std::env::temp_dir().join(format!("jait-hosts-{tag}-{}", std::process::id()));
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        core
    }

    fn body() -> serde_json::Value {
        json!({"hosts": [
            {"id": 12, "status": "online", "protocol_version": 1, "reported_at": "2026-12-09T10:00:00Z",
             "terminals": [{"id": "t1", "state": "needs_you"}, {"id": "t2", "state": "working"}]},
            {"id": 13, "status": "offline", "protocol_version": null, "reported_at": null, "terminals": []},
            {"id": 14, "status": "asleep", "protocol_version": 1, "reported_at": "2026-12-09T09:00:00Z", "terminals": []}
        ]})
    }

    #[test]
    fn nothing_is_known_before_the_first_refresh() {
        let rails = FakeRails::start();
        assert!(core(&rails, "empty").rails_hosts().is_empty());
    }

    #[test]
    fn refresh_returns_each_host_with_status_and_terminal_states() {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/hosts", body());
        let core = core(&rails, "query");
        let hosts = core.refresh_rails_hosts().unwrap();
        assert_eq!(hosts.len(), 3);
        assert_eq!(hosts[0].host_id, "12");
        assert_eq!(hosts[0].protocol_version, Some(1));
        assert_eq!(hosts[0].status, RailsHostStatus::Online);
        assert_eq!(hosts[0].reported_at.as_deref(), Some("2026-12-09T10:00:00Z"));
        assert_eq!(
            hosts[0].terminals,
            vec![
                RailsTerminal { id: "t1".into(), state: RailsTerminalState::NeedsYou },
                RailsTerminal { id: "t2".into(), state: RailsTerminalState::Working },
            ]
        );
        assert_eq!(hosts[1].status, RailsHostStatus::Offline);
        assert_eq!(hosts[2].status, RailsHostStatus::Asleep);
        assert!(hosts[2].terminals.is_empty());
        assert_eq!(core.rails_hosts(), hosts);
    }

    #[test]
    fn a_304_keeps_the_last_rows_and_the_etag_is_sent() {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/hosts", body());
        rails.set_etag("/api/v1/hosts", "\"v1\"");
        let core = core(&rails, "etag");
        let first = core.refresh_rails_hosts().unwrap();
        let second = core.refresh_rails_hosts().unwrap();
        assert_eq!(first, second);
        let sent = rails.requests_to("GET", "/api/v1/hosts");
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].if_none_match, None);
        assert_eq!(sent[1].if_none_match.as_deref(), Some("\"v1\""));
        // The server's copy changes: the new ETag no longer matches, rows replace.
        rails.json("GET", "/api/v1/hosts", json!({"hosts": [{"id": 12, "status": "offline", "terminals": []}]}));
        rails.set_etag("/api/v1/hosts", "\"v2\"");
        let third = core.refresh_rails_hosts().unwrap();
        assert_eq!(third.len(), 1);
        assert_eq!(third[0].status, RailsHostStatus::Offline);
    }

    #[test]
    fn a_failed_refresh_keeps_what_was_known_and_a_401_is_unauthorized() {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/hosts", body());
        let core = core(&rails, "fail");
        core.refresh_rails_hosts().unwrap();
        rails.on("GET", "/api/v1/hosts", |_| Reply { status: 500, body: json!({"error": "boom"}) });
        assert!(matches!(core.refresh_rails_hosts(), Err(CoreError::Network(_))));
        assert_eq!(core.rails_hosts().len(), 3);
        rails.on("GET", "/api/v1/hosts", |_| Reply { status: 401, body: json!({"error": "no"}) });
        assert!(matches!(core.refresh_rails_hosts(), Err(CoreError::Unauthorized)));
    }
}
