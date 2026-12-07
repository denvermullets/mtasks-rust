//! The live pairing token (ADR 0010): one at a time, in memory only.
//!
//! `begin` mints a fresh token that lasts [`TOKEN_TTL_SECS`] and works for one
//! device; it voids any earlier token. The token is never written to SQLite, so
//! a Host restart voids it. Admission reads it through [`Pairing::live`] and
//! marks it spent with [`Pairing::spend`]. The clock is injectable for tests.

use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::oneshot;

use crate::admission::LiveToken;

/// How long a pairing token lasts.
pub const TOKEN_TTL_SECS: u64 = 5 * 60;

/// How long a device waits for the owner to click Approve (ADR 0010).
pub const APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);

/// A device waiting for Approve (JRST-853).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingInfo {
    pub pairing_id: String,
    pub node_name: String,
    pub login: String,
}

struct Waiting {
    info: PendingInfo,
    decide: oneshot::Sender<bool>,
}

type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;
type AddressSource = Arc<dyn Fn() -> Option<String> + Send + Sync>;

pub struct Pairing {
    live: Mutex<Option<LiveToken>>,
    clock: Clock,
    address: Mutex<AddressSource>,
    /// Devices holding a valid token and waiting for Approve, by pairing id.
    waiting: Mutex<HashMap<String, Waiting>>,
    approval_timeout: Mutex<Duration>,
}

impl Default for Pairing {
    fn default() -> Self {
        Self::with_clock(Arc::new(unix_now))
    }
}

impl Pairing {
    /// Use `clock` (unix seconds) instead of the system clock.
    pub fn with_clock(clock: Clock) -> Self {
        Pairing { live: Mutex::new(None), clock, address: Mutex::new(Arc::new(tailnet_address)),
            waiting: Mutex::new(HashMap::new()),
            approval_timeout: Mutex::new(APPROVAL_TIMEOUT),
        }
    }

    /// How long a pending device waits for Approve.
    pub fn approval_timeout(&self) -> Duration {
        *self.approval_timeout.lock().unwrap()
    }

    /// Replace the Approve timeout (tests).
    pub fn set_approval_timeout(&self, t: Duration) {
        *self.approval_timeout.lock().unwrap() = t;
    }

    /// Hold a device for Approve. The receiver yields `true` on Approve and
    /// `false` on Deny; a dropped sender (release) reads as Deny.
    pub fn hold(&self, node_name: &str, login: &str) -> (PendingInfo, oneshot::Receiver<bool>) {
        let info = PendingInfo {
            pairing_id: random_token()[..16].to_string(),
            node_name: node_name.to_string(),
            login: login.to_string(),
        };
        let (tx, rx) = oneshot::channel();
        self.waiting
            .lock()
            .unwrap()
            .insert(info.pairing_id.clone(), Waiting { info: info.clone(), decide: tx });
        (info, rx)
    }

    /// Approve or Deny the waiting device. False if there is none under this id.
    pub fn resolve(&self, pairing_id: &str, approve: bool) -> bool {
        match self.waiting.lock().unwrap().remove(pairing_id) {
            Some(w) => w.decide.send(approve).is_ok(),
            None => false,
        }
    }

    /// Forget a waiting device (it left, timed out or was decided).
    pub fn release(&self, pairing_id: &str) {
        self.waiting.lock().unwrap().remove(pairing_id);
    }

    /// Devices waiting for Approve now (a desktop that connects late shows them).
    pub fn pending(&self) -> Vec<PendingInfo> {
        self.waiting.lock().unwrap().values().map(|w| w.info.clone()).collect()
    }

    /// Replace how the Host finds its own tailnet address (tests).
    pub fn set_address_source(&self, source: AddressSource) {
        *self.address.lock().unwrap() = source;
    }

    /// The Host's tailnet address, if Tailscale is up. Blocking (runs the CLI).
    pub fn address(&self) -> Option<String> {
        let source = self.address.lock().unwrap().clone();
        source()
    }

    pub fn now(&self) -> u64 {
        (self.clock)()
    }

    /// Mint a fresh token, voiding any earlier one.
    pub fn begin(&self) -> LiveToken {
        let token =
            LiveToken { token: random_token(), expires_at: self.now() + TOKEN_TTL_SECS, used: false };
        *self.live.lock().unwrap() = Some(token.clone());
        token
    }

    /// Void the live token (the "Pair a phone" window closed). True if there was one.
    pub fn void(&self) -> bool {
        self.live.lock().unwrap().take().is_some()
    }

    /// The current token, if any (it may be expired or used; `admission` judges that).
    pub fn live(&self) -> Option<LiveToken> {
        self.live.lock().unwrap().clone()
    }

    /// Mark the live token spent if `token` is it and still good. True on success.
    pub fn spend(&self, token: &str) -> bool {
        let now = self.now();
        let mut live = self.live.lock().unwrap();
        match live.as_mut() {
            Some(t) if t.token == token && !t.used && now < t.expires_at => {
                t.used = true;
                true
            }
            _ => false,
        }
    }
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// 32 random bytes from the OS, hex encoded.
pub(crate) fn random_token() -> String {
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .expect("read /dev/urandom");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// This Mac's tailnet DNS name via the Tailscale app's CLI (the Homebrew one
/// talks to a different daemon). `None` when Tailscale is not running.
fn tailnet_address() -> Option<String> {
    let out = std::process::Command::new("/Applications/Tailscale.app/Contents/MacOS/Tailscale")
        .args(["status", "--json"])
        .output()
        .ok()?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let name = v.get("Self")?.get("DNSName")?.as_str()?;
    let name = name.trim_end_matches('.');
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn pairing() -> (Pairing, Arc<AtomicU64>) {
        let now = Arc::new(AtomicU64::new(1000));
        let n = now.clone();
        (Pairing::with_clock(Arc::new(move || n.load(Ordering::SeqCst))), now)
    }

    #[test]
    fn token_lasts_five_minutes() {
        let (p, now) = pairing();
        let t = p.begin();
        assert_eq!(t.expires_at, 1300);
        now.store(1299, Ordering::SeqCst);
        assert!(p.spend(&t.token), "good one second before expiry");
        let t = p.begin();
        now.store(1299 + 300, Ordering::SeqCst);
        assert!(!p.spend(&t.token), "dead at expires_at");
    }

    #[test]
    fn token_is_spent_after_one_use() {
        let (p, _) = pairing();
        let t = p.begin();
        assert!(p.spend(&t.token));
        assert!(!p.spend(&t.token));
        assert!(p.live().unwrap().used);
    }

    #[test]
    fn begin_again_voids_the_first() {
        let (p, _) = pairing();
        let a = p.begin();
        let b = p.begin();
        assert_ne!(a.token, b.token);
        assert!(!p.spend(&a.token));
        assert!(p.spend(&b.token));
    }

    #[test]
    fn resolve_answers_the_waiting_device_once() {
        let (p, _) = pairing();
        let (info, mut rx) = p.hold("phone", "me@x.com");
        assert_eq!(p.pending(), vec![info.clone()]);
        assert!(p.resolve(&info.pairing_id, true));
        assert_eq!(rx.try_recv(), Ok(true));
        assert!(!p.resolve(&info.pairing_id, true), "already decided");
        assert!(p.pending().is_empty());
        assert!(!p.resolve("nope", false));
    }

    #[test]
    fn release_reads_as_deny() {
        let (p, _) = pairing();
        let (info, mut rx) = p.hold("phone", "me@x.com");
        p.release(&info.pairing_id);
        assert!(rx.try_recv().is_err());
        assert!(!p.resolve(&info.pairing_id, true));
    }

    #[test]
    fn tokens_are_64_hex_chars() {
        let (p, _) = pairing();
        assert_eq!(p.begin().token.len(), 64);
    }
}
