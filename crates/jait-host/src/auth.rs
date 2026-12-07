//! Who may connect, decided from the `hello` (the seam JRST-851 fills in).
//!
//! The local socket is already owner-only (same uid, see `socket`), so today every
//! client that passes the protocol negotiation is admitted as whatever kind it
//! claims. JRST-851 replaces the body of [`admit`] with the device-secret check
//! (`hello.device_secret` against the devices store) and may add fields to
//! [`Admitted`]; nothing else needs to change.

use jait_proto::control::ClientKind;
use jait_proto::hello::Hello;

use crate::host::Ctx;
use crate::tailnet::Origin;

/// A client that passed admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Admitted {
    pub kind: ClientKind,
    /// The paired device's name; `None` for the desktop.
    pub device_name: Option<String>,
}

/// Admit or refuse a client. `Err` is the reason sent back in `HelloAnswer::Refused`.
///
/// `origin` says how the connection arrived (JRST-850): `Local` is the
/// owner-only socket; `Tailnet(who)` came through `tailscale serve` and `who`
/// is its WhoIs result (login, StableID, tagged, shared-in), the input
/// `admission::decide` needs.
pub fn admit(_ctx: &Ctx, hello: &Hello, origin: &Origin) -> Result<Admitted, String> {
    match origin {
        Origin::Local => Ok(Admitted { kind: hello.client, device_name: None }),
        // JRST-851 replaces this arm: admission::decide with `who`, the device
        // secret hash and the live pairing token. Until then a tailnet peer is
        // never admitted (and never as the desktop).
        Origin::Tailnet(_who) => Err("device pairing is not available yet".to_string()),
    }
}
