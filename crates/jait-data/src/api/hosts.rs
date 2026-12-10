//! `GET /api/v1/hosts` (`{"hosts": [...]}`): what Rails last heard from each of the user's Hosts
//! (ADR 0012). The phone reads it while it can't reach a Host, and on every
//! Live connection reconnect. Rails works out "silent for 25 min is offline"
//! at read time, so `status` is already final here.

use serde::{Deserialize, Deserializer};

use super::{ApiClient, ApiError, Conditional};

/// One Host as Rails last heard it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HostDto {
    /// The Host's Rails id (what a paired Host reports as its `host_id`), sent as `id`.
    #[serde(rename = "id", deserialize_with = "id_string")]
    pub host_id: String,
    /// `online`, `asleep` or `offline`, as Rails reports it.
    pub status: String,
    /// The Host protocol version it last reported, if it ever did.
    #[serde(default)]
    pub protocol_version: Option<i64>,
    /// When Rails last heard from the Host (ISO 8601), if it ever did.
    #[serde(default)]
    pub reported_at: Option<String>,
    #[serde(default)]
    pub terminals: Vec<HostTerminalDto>,
}

/// A Terminal in a Host's last report.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HostTerminalDto {
    #[serde(deserialize_with = "id_string")]
    pub id: String,
    /// The Terminal's state, e.g. `needs_you`, `working`, `idle`, `stopped`.
    pub state: String,
}

#[derive(Deserialize)]
struct Envelope {
    hosts: Vec<HostDto>,
}

/// Conditional fetch: pass the stored ETag; a 304 yields `NotModified`.
pub async fn list_conditional(
    client: &ApiClient,
    etag: Option<&str>,
) -> Result<Conditional<Vec<HostDto>>, ApiError> {
    Ok(match client.get_conditional::<Envelope>("api/v1/hosts", etag).await? {
        Conditional::NotModified => Conditional::NotModified,
        Conditional::Modified { data, etag } => Conditional::Modified { data: data.hosts, etag },
    })
}

/// Rails ids may arrive as numbers or strings; the phone treats them as text.
fn id_string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Id {
        Text(String),
        Num(i64),
    }
    Ok(match Id::deserialize(d)? {
        Id::Text(s) => s,
        Id::Num(n) => n.to_string(),
    })
}
