//! A device's request for a new desktop Tab (`open_tab`), held until the
//! desktop answers with `tab_opened`. Only the desktop app makes Tabs (ADR
//! 0007), so the Host relays the request and waits; with no desktop connected
//! there is nobody to ask.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::oneshot;

/// The desktop's answer: the new Tab's id, or why it couldn't open one.
pub type Answer = Result<String, String>;

pub struct TabRequests {
    waiting: Mutex<HashMap<String, oneshot::Sender<Answer>>>,
    desktops: Arc<AtomicUsize>,
    answer_within: Mutex<Duration>,
}

impl Default for TabRequests {
    fn default() -> Self {
        Self {
            waiting: Mutex::default(),
            desktops: Arc::default(),
            answer_within: Mutex::new(Duration::from_secs(10)),
        }
    }
}

/// Counts one desktop connection while it lives.
pub struct DesktopGuard(Arc<AtomicUsize>);

impl Drop for DesktopGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl TabRequests {
    /// A desktop connection started; dropping the guard ends it.
    pub fn desktop_connected(&self) -> DesktopGuard {
        self.desktops.fetch_add(1, Ordering::SeqCst);
        DesktopGuard(self.desktops.clone())
    }

    pub fn desktop_present(&self) -> bool {
        self.desktops.load(Ordering::SeqCst) > 0
    }

    /// How long a request waits for the desktop.
    pub fn answer_within(&self) -> Duration {
        *self.answer_within.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Tests only: shorten the wait.
    pub fn set_answer_within(&self, d: Duration) {
        *self.answer_within.lock().unwrap_or_else(|p| p.into_inner()) = d;
    }

    /// Hold a new request; its id goes to the desktop, the receiver gets the answer.
    pub fn open(&self) -> (String, oneshot::Receiver<Answer>) {
        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        self.lock().insert(id.clone(), tx);
        (id, rx)
    }

    /// The request gave up (timed out): a late answer finds nothing.
    pub fn forget(&self, request_id: &str) {
        self.lock().remove(request_id);
    }

    /// The desktop answered. False when nobody waits under `request_id`.
    pub fn answer(&self, request_id: &str, answer: Answer) -> bool {
        match self.lock().remove(request_id) {
            Some(tx) => tx.send(answer).is_ok(),
            None => false,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, oneshot::Sender<Answer>>> {
        self.waiting.lock().unwrap_or_else(|p| p.into_inner())
    }
}
