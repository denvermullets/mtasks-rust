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

/// A client that passed admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Admitted {
    pub kind: ClientKind,
    /// The paired device's name; `None` for the desktop.
    pub device_name: Option<String>,
}

/// Admit or refuse a client. `Err` is the reason sent back in `HelloAnswer::Refused`.
pub fn admit(_ctx: &Ctx, hello: &Hello) -> Result<Admitted, String> {
    // JRST-851: verify `hello.device_secret` for `ClientKind::Device`.
    Ok(Admitted { kind: hello.client, device_name: None })
}
