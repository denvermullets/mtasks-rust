//! Who may connect, decided from the `hello`.
//!
//! The local socket is already owner-only (same uid, see `socket`), so a local
//! client is admitted as whatever kind it claims. A tailnet client (JRST-851)
//! is admitted only as a Device, through `admission::decide`.

use jait_proto::control::ClientKind;
use jait_proto::hello::Hello;

use crate::admission::{self, Decision, Inputs, Presented, RefuseReason, StoredDevice, WhoIs};
use crate::host::Ctx;
use crate::locked;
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

/// A device holding a valid pairing token: it waits for the owner's Approve
/// (JRST-853). `session` runs the wait; [`approve`] finishes the pairing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeedsApproval {
    pub token: String,
    pub who: WhoIs,
}

/// What admission decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Admitted(Admitted),
    /// Hold the connection pending; ask the desktop.
    Approval(NeedsApproval),
}

/// Admit or refuse a client. `Err` is the reason sent back in `HelloAnswer::Refused`.
///
/// `origin` says how the connection arrived (JRST-850): `Local` is the
/// owner-only socket; `Tailnet(who)` came through `tailscale serve`. A tailnet
/// peer is admitted only as a Device: a known secret from the StableID it was
/// paired from, on the Mac's own login.
pub async fn admit(ctx: &Ctx, hello: &Hello, origin: &Origin) -> Result<Verdict, String> {
    match origin {
        Origin::Local => {
            Ok(Verdict::Admitted(Admitted { kind: hello.client, device_name: None, device_id: None }))
        }
        Origin::Tailnet(who) => admit_tailnet(ctx, hello, who).await,
    }
}

async fn admit_tailnet(ctx: &Ctx, hello: &Hello, who: &WhoIs) -> Result<Verdict, String> {
    // The desktop is the local socket only.
    if hello.client != ClientKind::Device {
        return Err("only a paired device may connect over the tailnet".to_string());
    }
    // The status CLI blocks: run it on the blocking pool, as tailnet.rs does.
    let backend = ctx.tailnet.backend();
    let mac_login = tokio::task::spawn_blocking(move || {
        backend.and_then(|b| b.status()).and_then(|s| s.login)
    })
    .await
    .ok()
    .flatten()
    .ok_or_else(|| "the Mac's Tailscale login is unknown".to_string())?;

    // A login change since pairing voids every device (JRST-859).
    if ctx.void_pairings_if_login_changed(&mac_login) > 0 {
        return Err(refusal(RefuseReason::PairingVoid).to_string());
    }

    let presented = match (&hello.device_secret, &hello.pairing_token) {
        (Some(secret), _) => Presented::DeviceSecretHash(devices::hash_secret(secret)),
        (None, Some(token)) => Presented::PairingToken(token.clone()),
        (None, None) => Presented::Nothing,
    };
    let now = ctx.pairing.now();
    let live = ctx.pairing.live();
    let db = locked(&ctx.db);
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
            Ok(Verdict::Admitted(Admitted {
                kind: ClientKind::Device,
                device_name: name,
                device_id: Some(device_id),
            }))
        }
        Decision::NeedsApprove => match presented {
            Presented::PairingToken(token) => {
                Ok(Verdict::Approval(NeedsApproval { token, who: who.clone() }))
            }
            _ => Err(refusal(RefuseReason::NothingPresented).to_string()),
        },
        Decision::Refuse(reason) => Err(refusal(reason).to_string()),
    }
}

/// The device was approved: issue its secret, store only the hash under its
/// StableID (replacing an older pairing from the same node) and admit it.
/// Returns the admitted device and the secret, which is shown to the device
/// once and never kept.
pub fn approve(ctx: &Ctx, who: &WhoIs) -> Result<(Admitted, String), String> {
    let secret = crate::pairing::random_token();
    let name = if who.node_name.is_empty() { "Phone".to_string() } else { who.node_name.clone() };
    let now = ctx.pairing.now() as i64;
    let device = devices::PairedDevice {
        id: crate::pairing::random_token()[..16].to_string(),
        name: name.clone(),
        stable_id: who.stable_id.clone(),
        login: who.login.clone(),
        secret_hash: devices::hash_secret(&secret),
        paired_at: now,
        last_seen: Some(now),
    };
    let replaced = {
        let db = ctx.db.lock().unwrap_or_else(|p| p.into_inner());
        let replaced = devices::find_by_stable_id(&db, &who.stable_id).ok().flatten();
        devices::pair(&db, &device).map_err(|_| "the device could not be saved".to_string())?;
        replaced
    };
    // The old pairing's secret is gone: end whatever it still has open.
    if let Some(old) = replaced.filter(|old| old.id != device.id) {
        ctx.close_device_sessions(&old.id);
    }
    ctx.devices_changed();
    let admitted =
        Admitted { kind: ClientKind::Device, device_name: Some(name), device_id: Some(device.id) };
    Ok((admitted, secret))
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

/// What a device sees when the owner says no, or does not answer.
pub const DENIED: &str = "pairing was denied on the Mac";
pub const APPROVAL_TIMED_OUT: &str = "pairing timed out waiting for approval on the Mac";
