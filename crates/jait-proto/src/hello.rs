//! hello handshake and protocol version negotiation (JRST-784, ADR 0011).
//!
//! The client opens with a [`Hello`]; the Host answers with a [`HelloAnswer`]. [`negotiate`] is the
//! pure decision: the Host serves its own major N and N-1, minor versions only add things, and the
//! snapshot format is the newest one both sides read (or VT re-emit when there is none).

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::control::{ClientKind, Revision};

/// Protocol major version this build speaks. Bump on a breaking change.
pub const PROTOCOL_MAJOR: u32 = 1;
/// Protocol minor version this build speaks. Minors only add things.
pub const PROTOCOL_MINOR: u32 = 2;

/// Snapshot formats this build reads, oldest first. Format 1 is libghostty's snapshot stream
/// (`jait_term::snapshot`, docs/adr/0009). VT re-emit is always available and needs no entry.
pub const SNAPSHOT_FORMATS: &[u32] = &[1];

/// A protocol version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolVersion {
    pub major: u32,
    pub minor: u32,
}

impl ProtocolVersion {
    pub const CURRENT: ProtocolVersion =
        ProtocolVersion { major: PROTOCOL_MAJOR, minor: PROTOCOL_MINOR };
}

impl fmt::Display for ProtocolVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// How the catch-up snapshot of a Terminal is encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "version", rename_all = "snake_case")]
pub enum SnapshotFormat {
    /// The newest format both sides read, by version number.
    Versioned(u32),
    /// Fallback: re-emit the screen as VT escape sequences.
    VtReemit,
}

/// First message a client sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub version: ProtocolVersion,
    /// Snapshot formats the client reads.
    #[serde(default)]
    pub snapshot_formats: Vec<u32>,
    pub client: ClientKind,
    /// Device secret; devices only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_secret: Option<String>,
    /// The one-time pairing token from the QR code; a device pairing for the
    /// first time sends this instead of a secret (JRST-853).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pairing_token: Option<String>,
    /// On resume: `terminal_id -> last seq` the client has seen.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub resume: BTreeMap<String, u64>,
    /// On resume: the last roster revision the client has seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roster_revision: Option<Revision>,
}

impl Hello {
    /// A fresh (non-resuming) hello for this build.
    pub fn new(client: ClientKind) -> Hello {
        Hello {
            version: ProtocolVersion::CURRENT,
            snapshot_formats: SNAPSHOT_FORMATS.to_vec(),
            client,
            device_secret: None,
            pairing_token: None,
            resume: BTreeMap::new(),
            roster_revision: None,
        }
    }
}

/// The Host's answer to a [`Hello`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum HelloAnswer {
    Accepted {
        /// The Host's own version.
        host_version: ProtocolVersion,
        snapshot_format: SnapshotFormat,
        /// The Host's Rails `host_id`, when it has registered with Rails (minor 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        /// This device's own display name as the Host stores it (K9). Sent only to a
        /// Paired device; older Hosts omit it and older clients ignore it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_name: Option<String>,
    },
    Refused {
        host_version: ProtocolVersion,
        /// Display text only; clients decide from `code` (ADR 0022).
        reason: String,
        /// Why, machine-readable. Absent from an older Host's answer (decodes as
        /// [`RefuseCode::Unknown`]); older clients ignore it.
        #[serde(default)]
        code: RefuseCode,
    },
    /// A device with a valid pairing token is waiting for the owner to Approve
    /// on the Mac (JRST-853). Sent first; the final answer follows on the same
    /// connection: [`HelloAnswer::Paired`] on Approve, `Refused` on Deny or timeout.
    Pending {
        host_version: ProtocolVersion,
        message: String,
    },
    /// Approved: accepted as a new Paired device. `device_secret` is sent this
    /// once and never again (only its hash is kept); the device stores it and
    /// presents it as `Hello::device_secret` from then on.
    Paired {
        host_version: ProtocolVersion,
        snapshot_format: SnapshotFormat,
        device_secret: String,
        /// The Host's Rails `host_id`, when it has registered with Rails (minor 1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        /// This device's own display name as the Host stores it (K9). Sent only to a
        /// Paired device; older Hosts omit it and older clients ignore it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_name: Option<String>,
    },
    #[serde(other)]
    Unknown,
}

/// Why a Host refused a client, in a form a phone can act on without reading English (ADR 0022).
/// Mirrors the Host's admission reasons plus the other refusal paths.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefuseCode {
    /// The protocol version is not served.
    UnsupportedVersion,
    /// Only a paired device may connect over the tailnet.
    NotADevice,
    /// The Mac's Tailscale login can't be read right now (transient).
    LoginUnknown,
    /// The Host could not read or write its device list (transient).
    Unavailable,
    Tagged,
    SharedIn,
    DifferentLogin,
    /// The Mac's Tailscale account changed since pairing: every pairing is void.
    PairingVoid,
    NothingPresented,
    /// The secret is not paired (removed on the Mac, or never was).
    UnknownSecret,
    /// A valid secret, but from another Tailscale node.
    WrongNode,
    UnknownToken,
    TokenExpired,
    TokenUsed,
    /// The owner pressed Deny on the Mac.
    Denied,
    /// Nobody approved in time.
    ApprovalTimedOut,
    /// A code this build doesn't know, or an answer from a Host that sends none.
    #[default]
    #[serde(other)]
    Unknown,
}

/// What [`negotiate`] decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Negotiated {
    Serve { snapshot_format: SnapshotFormat },
    Refuse { reason: String },
}

/// Decide whether a Host speaking `host` serves a client speaking `client`: same major or
/// one major older (N-1) is served; anything else is refused with a reason naming both versions.
/// Minor versions never decide anything. `host_formats` / `client_formats` are the snapshot
/// formats each side reads.
pub fn negotiate(
    host: ProtocolVersion,
    host_formats: &[u32],
    client: ProtocolVersion,
    client_formats: &[u32],
) -> Negotiated {
    if client.major > host.major || client.major + 1 < host.major {
        return Negotiated::Refuse {
            reason: format!(
                "protocol {client} is not supported by this Host (protocol {host}); \
                 it serves {} and {}",
                host.major,
                host.major.saturating_sub(1)
            ),
        };
    }
    Negotiated::Serve { snapshot_format: pick_snapshot(host_formats, client_formats) }
}

/// The newest snapshot format both sides read, or VT re-emit when there is none.
pub fn pick_snapshot(host_formats: &[u32], client_formats: &[u32]) -> SnapshotFormat {
    host_formats
        .iter()
        .filter(|f| client_formats.contains(f))
        .max()
        .map_or(SnapshotFormat::VtReemit, |f| SnapshotFormat::Versioned(*f))
}

/// Build the answer a Host sends for `hello`, using this build's constants.
pub fn answer(hello: &Hello) -> HelloAnswer {
    let host_version = ProtocolVersion::CURRENT;
    match negotiate(host_version, SNAPSHOT_FORMATS, hello.version, &hello.snapshot_formats) {
        Negotiated::Serve { snapshot_format } => {
            HelloAnswer::Accepted { host_version, snapshot_format, host_id: None, device_name: None }
        }
        Negotiated::Refuse { reason } => {
            HelloAnswer::Refused { host_version, reason, code: RefuseCode::UnsupportedVersion }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(major: u32, minor: u32) -> ProtocolVersion {
        ProtocolVersion { major, minor }
    }

    #[test]
    fn hello_roundtrips() {
        let mut h = Hello::new(ClientKind::Device);
        h.device_secret = Some("s3".into());
        h.resume.insert("t-1".into(), 42);
        h.roster_revision = Some(9);
        h.snapshot_formats = vec![1, 2];
        let text = serde_json::to_string(&h).unwrap();
        assert_eq!(serde_json::from_str::<Hello>(&text).unwrap(), h);
    }

    #[test]
    fn minimal_hello_decodes_with_defaults() {
        let h: Hello =
            serde_json::from_str(r#"{"version":{"major":1,"minor":0},"client":"desktop"}"#)
                .unwrap();
        assert!(h.resume.is_empty() && h.snapshot_formats.is_empty());
        assert_eq!(h.device_secret, None);
    }

    #[test]
    fn answers_roundtrip() {
        for a in [
            HelloAnswer::Accepted {
                host_version: v(2, 1),
                snapshot_format: SnapshotFormat::Versioned(3),
                host_id: Some("h-1".into()),
                device_name: Some("Pixel".into()),
            },
            HelloAnswer::Accepted {
                host_version: v(2, 1),
                snapshot_format: SnapshotFormat::VtReemit,
                host_id: None,
                device_name: None,
            },
            HelloAnswer::Refused {
                host_version: v(2, 1),
                reason: "no".into(),
                code: RefuseCode::WrongNode,
            },
            HelloAnswer::Pending { host_version: v(2, 1), message: "wait".into() },
            HelloAnswer::Paired {
                host_version: v(2, 1),
                snapshot_format: SnapshotFormat::VtReemit,
                device_secret: "sec".into(),
                host_id: Some("h-1".into()),
                device_name: Some("Pixel".into()),
            },
        ] {
            let text = serde_json::to_string(&a).unwrap();
            assert_eq!(serde_json::from_str::<HelloAnswer>(&text).unwrap(), a);
        }
        let unk: HelloAnswer = serde_json::from_str(r#"{"result":"later"}"#).unwrap();
        assert_eq!(unk, HelloAnswer::Unknown);
    }

    #[test]
    fn a_pre_host_id_answer_still_decodes_and_an_absent_id_is_not_sent() {
        let old = r#"{"result":"accepted","host_version":{"major":1,"minor":0},"snapshot_format":{"kind":"vt_reemit"}}"#;
        assert!(matches!(
            serde_json::from_str::<HelloAnswer>(old).unwrap(),
            HelloAnswer::Accepted { host_id: None, .. }
        ));
        let a = HelloAnswer::Accepted {
            host_version: v(1, 1),
            snapshot_format: SnapshotFormat::VtReemit,
            host_id: None,
            device_name: None,
        };
        assert!(!serde_json::to_string(&a).unwrap().contains("host_id"));
        assert!(!serde_json::to_string(&a).unwrap().contains("device_name"));
        // K9: an older Host's answer has no device_name.
        assert!(matches!(
            serde_json::from_str::<HelloAnswer>(old).unwrap(),
            HelloAnswer::Accepted { device_name: None, .. }
        ));
    }

    #[test]
    fn refused_code_is_snake_case_and_optional_on_the_wire() {
        let a = HelloAnswer::Refused {
            host_version: v(1, 0),
            reason: "x".into(),
            code: RefuseCode::UnknownSecret,
        };
        assert!(serde_json::to_string(&a).unwrap().contains(r#""code":"unknown_secret""#));
        // An older Host sends no code; a newer Host may send one we don't know.
        let old: HelloAnswer = serde_json::from_str(
            r#"{"result":"refused","host_version":{"major":1,"minor":0},"reason":"x"}"#,
        )
        .unwrap();
        assert!(matches!(old, HelloAnswer::Refused { code: RefuseCode::Unknown, .. }));
        let new: HelloAnswer = serde_json::from_str(
            r#"{"result":"refused","host_version":{"major":1,"minor":0},"reason":"x","code":"later"}"#,
        )
        .unwrap();
        assert!(matches!(new, HelloAnswer::Refused { code: RefuseCode::Unknown, .. }));
    }

    #[test]
    fn same_major_and_any_minor_served() {
        for minor in [0, 1, 7] {
            assert!(matches!(
                negotiate(v(3, 2), &[], v(3, minor), &[]),
                Negotiated::Serve { .. }
            ));
        }
    }

    #[test]
    fn previous_major_served() {
        assert!(matches!(negotiate(v(3, 0), &[], v(2, 9), &[]), Negotiated::Serve { .. }));
    }

    #[test]
    fn two_majors_back_and_newer_major_refused_naming_both() {
        for client in [v(1, 0), v(4, 0)] {
            match negotiate(v(3, 2), &[], client, &[]) {
                Negotiated::Refuse { reason } => {
                    assert!(reason.contains(&client.to_string()), "{reason}");
                    assert!(reason.contains("3.2"), "{reason}");
                }
                other => panic!("expected refusal, got {other:?}"),
            }
        }
    }

    #[test]
    fn major_zero_host_does_not_underflow() {
        assert!(matches!(negotiate(v(0, 1), &[], v(0, 1), &[]), Negotiated::Serve { .. }));
        assert!(matches!(negotiate(v(0, 1), &[], v(1, 0), &[]), Negotiated::Refuse { .. }));
    }

    #[test]
    fn snapshot_is_newest_common_or_vt_reemit() {
        assert_eq!(pick_snapshot(&[1, 2, 3], &[2, 3, 4]), SnapshotFormat::Versioned(3));
        assert_eq!(pick_snapshot(&[1, 2], &[3]), SnapshotFormat::VtReemit);
        assert_eq!(pick_snapshot(&[1], &[]), SnapshotFormat::VtReemit);
        assert_eq!(pick_snapshot(&[], &[1]), SnapshotFormat::VtReemit);
        assert_eq!(
            negotiate(v(1, 0), &[1, 2], v(1, 0), &[1, 2]),
            Negotiated::Serve { snapshot_format: SnapshotFormat::Versioned(2) }
        );
    }

    #[test]
    fn answer_serves_own_hello() {
        let a = answer(&Hello::new(ClientKind::Desktop));
        assert!(matches!(a, HelloAnswer::Accepted { .. }));
    }
}
