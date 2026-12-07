//! Who may connect, decided from the `hello`.
//!
//! The local socket is already owner-only (same uid, see `socket`), so a local
//! client is admitted as whatever kind it claims. A tailnet client (JRST-851)
//! is admitted only as a Device, through `admission::decide`.

use jait_proto::control::ClientKind;
use jait_proto::hello::Hello;

use crate::admission::{self, Decision, Inputs, Presented, RefuseReason, StoredDevice, WhoIs};
use crate::host::Ctx;
use crate::store::devices;
use crate::tailnet::Origin;

/// A client that passed admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Admitted {
    pub kind: ClientKind,
    /// The paired device's name; `None` for the desktop.
    pub device_name: Option<String>,
    /// The paired device's id; `None` for the desktop.
    pub device_id: Option<String>,
}

/// Admit or refuse a client. `Err` is the reason sent back in `HelloAnswer::Refused`.
///
/// `origin` says how the connection arrived (JRST-850): `Local` is the
/// owner-only socket; `Tailnet(who)` came through `tailscale serve`. A tailnet
/// peer is admitted only as a Device: a known secret from the StableID it was
/// paired from, on the Mac's own login.
pub fn admit(ctx: &Ctx, hello: &Hello, origin: &Origin) -> Result<Admitted, String> {
    match origin {
        Origin::Local => Ok(Admitted { kind: hello.client, device_name: None, device_id: None }),
        Origin::Tailnet(who) => admit_tailnet(ctx, hello, who),
    }
}

fn admit_tailnet(ctx: &Ctx, hello: &Hello, who: &WhoIs) -> Result<Admitted, String> {
    // The desktop is the local socket only.
    if hello.client != ClientKind::Device {
        return Err("only a paired device may connect over the tailnet".to_string());
    }
    // The status CLI blocks; the Host runs a multi-thread runtime.
    let mac_login = tokio::task::block_in_place(|| {
        ctx.tailnet.backend().and_then(|b| b.status()).and_then(|s| s.login)
    })
    .ok_or_else(|| "the Mac's Tailscale login is unknown".to_string())?;

    // A login change since pairing voids every device (JRST-859).
    if ctx.void_pairings_if_login_changed(&mac_login) > 0 {
        return Err(refusal(RefuseReason::PairingVoid).to_string());
    }

    let presented = match &hello.device_secret {
        Some(secret) => Presented::DeviceSecretHash(devices::hash_secret(secret)),
        None => Presented::Nothing,
    };
    let now = ctx.pairing.now();
    let live = ctx.pairing.live();
    let db = ctx.db.lock().unwrap();
    let rows = devices::list(&db).map_err(|_| "the device list is unavailable".to_string())?;
    let stored: Vec<StoredDevice> = rows
        .iter()
        .map(|d| StoredDevice {
            device_id: d.id.clone(),
            stable_id: d.stable_id.clone(),
            login: d.login.clone(),
            secret_hash: d.secret_hash.clone(),
        })
        .collect();
    let decision = admission::decide(&Inputs {
        whois: who,
        mac_login: &mac_login,
        presented: &presented,
        live_token: live.as_ref(),
        devices: &stored,
        now,
    });
    match decision {
        Decision::Admit { device_id } => {
            let name = rows.iter().find(|d| d.id == device_id).map(|d| d.name.clone());
            let _ = devices::touch_last_seen(&db, &device_id, now as i64);
            Ok(Admitted { kind: ClientKind::Device, device_name: name, device_id: Some(device_id) })
        }
        Decision::NeedsApprove => Err("pairing approval is not available yet".to_string()),
        Decision::Refuse(reason) => Err(refusal(reason).to_string()),
    }
}

/// The words a refused device sees.
fn refusal(reason: RefuseReason) -> &'static str {
    use RefuseReason::*;
    match reason {
        Tagged => "tagged Tailscale nodes cannot pair",
        SharedIn => "devices shared in from another tailnet cannot pair",
        DifferentLogin => "this device is signed in to a different Tailscale account than the Mac",
        PairingVoid => "this pairing is void; pair the device again",
        NothingPresented | UnknownSecret => "this device is not paired",
        WrongNode => "this device secret belongs to another device",
        UnknownToken | TokenExpired | TokenUsed => "the pairing code is not valid",
    }
}
