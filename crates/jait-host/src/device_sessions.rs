//! Which live connections belong to which Paired device (JRST-857/858/859).
//!
//! `session::serve` registers a device's connection after admission and waits
//! on the returned receiver; removing a device (or voiding every pairing)
//! signals it and the connection closes at once.

use std::sync::Mutex;

use tokio::sync::watch;

struct Entry {
    session_id: u64,
    device_id: String,
    kill: watch::Sender<bool>,
}

#[derive(Default)]
pub struct DeviceSessions {
    live: Mutex<Vec<Entry>>,
}

impl DeviceSessions {
    /// Track a device connection; the receiver turns `true` when it must close.
    pub fn register(&self, session_id: u64, device_id: &str) -> watch::Receiver<bool> {
        let (kill, rx) = watch::channel(false);
        self.lock().push(Entry { session_id, device_id: device_id.to_string(), kill });
        rx
    }

    /// The connection ended by itself.
    pub fn unregister(&self, session_id: u64) {
        self.lock().retain(|e| e.session_id != session_id);
    }

    /// Signal every connection of `device_id`; returns their session ids.
    pub fn close_device(&self, device_id: &str) -> Vec<u64> {
        self.close_where(|e| e.device_id == device_id)
    }

    /// Signal every device connection; returns their session ids.
    pub fn close_all(&self) -> Vec<u64> {
        self.close_where(|_| true)
    }

    pub fn count(&self) -> usize {
        self.lock().len()
    }

    fn close_where(&self, pick: impl Fn(&Entry) -> bool) -> Vec<u64> {
        let mut live = self.lock();
        let mut ids = Vec::new();
        live.retain(|e| {
            if pick(e) {
                let _ = e.kill.send(true);
                ids.push(e.session_id);
                false
            } else {
                true
            }
        });
        ids
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Entry>> {
        self.live.lock().unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_a_device_signals_only_its_sessions() {
        let d = DeviceSessions::default();
        let a = d.register(1, "d1");
        let b = d.register(2, "d2");
        let c = d.register(3, "d1");
        assert_eq!(d.close_device("d1"), vec![1, 3]);
        assert!(*a.borrow() && *c.borrow());
        assert!(!*b.borrow());
        assert_eq!(d.count(), 1);
        assert_eq!(d.close_all(), vec![2]);
        assert!(*b.borrow());
    }
}
