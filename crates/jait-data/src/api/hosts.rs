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

/// What `POST /api/v1/hosts` hands back: the Host's Rails id and its new
/// `host`-scoped token (shown once; the desktop passes it to the Host).
#[derive(Clone, PartialEq, Eq)]
pub struct Registered {
    pub host_id: String,
    pub token: String,
}

/// Never print the token, even in a `{:?}` of a whole answer.
impl std::fmt::Debug for Registered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registered").field("host_id", &self.host_id).field("token", &"<redacted>").finish()
    }
}

#[derive(Deserialize)]
struct RegisterEnvelope {
    host: RegisterHost,
    token: String,
}

#[derive(Deserialize)]
struct RegisterHost {
    #[serde(deserialize_with = "id_string")]
    id: String,
}

/// Register a Host with the signed-in user (ADR 0012). With `host_id` (one
/// this user already owns), Rails keeps the Host and rotates its token
/// instead of making a new one.
pub async fn register(client: &ApiClient, host_id: Option<&str>) -> Result<Registered, ApiError> {
    let body = match host_id {
        Some(id) => serde_json::json!({ "host_id": id }),
        None => serde_json::json!({}),
    };
    let r: RegisterEnvelope = client.post("api/v1/hosts", &body).await?;
    Ok(Registered { host_id: r.host.id, token: r.token })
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
