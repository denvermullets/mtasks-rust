//! Pure pairing-admission decision (JRST-848, ADR 0010, "Seam 2").
//!
//! Decides whether a tailnet connection is let in. No IO, no clock, no store:
//! the caller supplies the WhoIs result, the Mac's own Tailscale login, what the
//! client presented, the live pairing token and the stored device rows.
//!
//! `StoredDevice` is the minimal row shape this decision needs. The Paired
//! devices store (JRST-849) owns the full row and maps it onto this type.
//! Hashing the presented secret is also the caller's job (it needs the store's
//! hash function), so the decision compares hashes only.

/// What `tailscale whois` says about the connecting node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhoIs {
    pub login: String,
    pub stable_id: String,
    /// The node carries ACL tags (a tagged node has no user).
    pub tagged: bool,
    /// The node was shared in from another tailnet.
    pub shared_in: bool,
    /// The node's name (short hostname), shown in the Approve dialog.
    pub node_name: String,
}

/// What the client presented at hello.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Presented {
    Nothing,
    /// The one-time token from the QR code.
    PairingToken(String),
    /// Hash of the device secret the client sent.
    DeviceSecretHash(String),
}

/// The pairing token the Host minted for the open "Pair a phone" window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveToken {
    pub token: String,
    /// Unix seconds; the token is dead at `now >= expires_at`.
    pub expires_at: u64,
    pub used: bool,
}

/// The fields of a Paired device row that admission looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredDevice {
    pub device_id: String,
    pub stable_id: String,
    pub login: String,
    pub secret_hash: String,
}

#[derive(Debug, Clone, Copy)]
pub struct Inputs<'a> {
    pub whois: &'a WhoIs,
    /// The Mac's own Tailscale login.
    pub mac_login: &'a str,
    pub presented: &'a Presented,
    pub live_token: Option<&'a LiveToken>,
    pub devices: &'a [StoredDevice],
    /// Unix seconds.
    pub now: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefuseReason {
    Tagged,
    SharedIn,
    DifferentLogin,
    /// The device was paired under another Mac login, so its pairing is void.
    PairingVoid,
    NothingPresented,
    UnknownSecret,
    /// A valid secret, but from a different Tailscale node.
    WrongNode,
    UnknownToken,
    TokenExpired,
    TokenUsed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Let in as this Paired device.
    Admit { device_id: String },
    /// A fresh pairing token: the owner must click Approve on the Mac.
    NeedsApprove,
    Refuse(RefuseReason),
}

pub fn decide(i: &Inputs) -> Decision {
    use RefuseReason::*;
    if i.whois.tagged {
        return Decision::Refuse(Tagged);
    }
    if i.whois.shared_in {
        return Decision::Refuse(SharedIn);
    }
    if i.whois.login != i.mac_login {
        return Decision::Refuse(DifferentLogin);
    }
    match i.presented {
        Presented::Nothing => Decision::Refuse(NothingPresented),
        Presented::PairingToken(t) => match i.live_token {
            Some(live) if ct_eq(&live.token, t) => {
                if live.used {
                    Decision::Refuse(TokenUsed)
                } else if i.now >= live.expires_at {
                    Decision::Refuse(TokenExpired)
                } else {
                    Decision::NeedsApprove
                }
            }
            _ => Decision::Refuse(UnknownToken),
        },
        Presented::DeviceSecretHash(h) => {
            let Some(d) = i.devices.iter().find(|d| ct_eq(&d.secret_hash, h)) else {
                return Decision::Refuse(UnknownSecret);
            };
            if d.login != i.mac_login {
                Decision::Refuse(PairingVoid)
            } else if d.stable_id != i.whois.stable_id {
                Decision::Refuse(WrongNode)
            } else {
                Decision::Admit { device_id: d.device_id.clone() }
            }
        }
    }
}

/// Equality that doesn't stop at the first differing byte.
fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut diff = (a.len() != b.len()) as u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use Decision::*;
    use RefuseReason::*;

    const NOW: u64 = 1_000;

    fn whois() -> WhoIs {
        WhoIs { login: "me@x.com".into(), stable_id: "nPhone".into(), tagged: false, shared_in: false, node_name: "phone".into() }
    }
    fn dev(login: &str, stable: &str) -> StoredDevice {
        StoredDevice { device_id: "d1".into(), stable_id: stable.into(), login: login.into(), secret_hash: "h1".into() }
    }
    fn token(expires_at: u64, used: bool) -> LiveToken {
        LiveToken { token: "tok".into(), expires_at, used }
    }
    fn secret() -> Presented {
        Presented::DeviceSecretHash("h1".into())
    }
    fn tok() -> Presented {
        Presented::PairingToken("tok".into())
    }

    fn run(
        w: &WhoIs,
        mac: &str,
        p: Presented,
        t: Option<LiveToken>,
        devs: &[StoredDevice],
    ) -> Decision {
        decide(&Inputs { whois: w, mac_login: mac, presented: &p, live_token: t.as_ref(), devices: devs, now: NOW })
    }

    #[test]
    fn secret_cases() {
        let ok = [dev("me@x.com", "nPhone")];
        let mut tagged = whois();
        tagged.tagged = true;
        let mut shared = whois();
        shared.shared_in = true;
        let mut other = whois();
        other.login = "you@x.com".into();
        let mut other_node = whois();
        other_node.stable_id = "nOther".into();

        let cases: Vec<(&str, Decision, Decision)> = vec![
            ("same login valid secret", run(&whois(), "me@x.com", secret(), None, &ok), Admit { device_id: "d1".into() }),
            ("different login", run(&other, "me@x.com", secret(), None, &ok), Refuse(DifferentLogin)),
            ("tagged", run(&tagged, "me@x.com", secret(), None, &ok), Refuse(Tagged)),
            ("shared-in", run(&shared, "me@x.com", secret(), None, &ok), Refuse(SharedIn)),
            ("secret from other StableID", run(&other_node, "me@x.com", secret(), None, &ok), Refuse(WrongNode)),
            ("stored login stale", run(&whois(), "me@x.com", secret(), None, &[dev("old@x.com", "nPhone")]), Refuse(PairingVoid)),
            ("unknown secret", run(&whois(), "me@x.com", Presented::DeviceSecretHash("zz".into()), None, &ok), Refuse(UnknownSecret)),
            ("no devices", run(&whois(), "me@x.com", secret(), None, &[]), Refuse(UnknownSecret)),
            ("nothing presented", run(&whois(), "me@x.com", Presented::Nothing, None, &ok), Refuse(NothingPresented)),
        ];
        for (name, got, want) in cases {
            assert_eq!(got, want, "{name}");
        }
    }

    #[test]
    fn mac_login_change_voids_every_pairing() {
        // The Mac signed in as someone else and the phone follows the new
        // account, but its stored row carries the old login.
        let mut w = whois();
        w.login = "new@x.com".into();
        let d = run(&w, "new@x.com", secret(), None, &[dev("me@x.com", "nPhone")]);
        assert_eq!(d, Refuse(PairingVoid));
    }

    #[test]
    fn token_cases() {
        let w = whois();
        let cases = [
            ("fresh", run(&w, "me@x.com", tok(), Some(token(NOW + 1, false)), &[]), NeedsApprove),
            ("expired", run(&w, "me@x.com", tok(), Some(token(NOW, false)), &[]), Refuse(TokenExpired)),
            ("long expired", run(&w, "me@x.com", tok(), Some(token(1, false)), &[]), Refuse(TokenExpired)),
            ("used", run(&w, "me@x.com", tok(), Some(token(NOW + 100, true)), &[]), Refuse(TokenUsed)),
            ("no live token", run(&w, "me@x.com", tok(), None, &[]), Refuse(UnknownToken)),
            ("wrong token", run(&w, "me@x.com", Presented::PairingToken("x".into()), Some(token(NOW + 100, false)), &[]), Refuse(UnknownToken)),
        ];
        for (name, got, want) in cases {
            assert_eq!(got, want, "{name}");
        }
    }

    #[test]
    fn token_from_wrong_account_or_kind_of_node_is_refused() {
        let live = Some(token(NOW + 100, false));
        let mut other = whois();
        other.login = "you@x.com".into();
        let mut tagged = whois();
        tagged.tagged = true;
        let mut shared = whois();
        shared.shared_in = true;
        assert_eq!(run(&other, "me@x.com", tok(), live.clone(), &[]), Refuse(DifferentLogin));
        assert_eq!(run(&tagged, "me@x.com", tok(), live.clone(), &[]), Refuse(Tagged));
        assert_eq!(run(&shared, "me@x.com", tok(), live, &[]), Refuse(SharedIn));
    }

    #[test]
    fn repairing_from_a_known_stable_id_needs_approve() {
        let d = run(&whois(), "me@x.com", tok(), Some(token(NOW + 5, false)), &[dev("me@x.com", "nPhone")]);
        assert_eq!(d, NeedsApprove);
    }
}
