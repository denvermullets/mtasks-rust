//! The threading model for libghostty-vt (JRAN-133): `Terminal` and
//! `RenderState` are not `Send`, so each one lives on its own Rust thread for
//! its whole life and the rest of the core talks to it through a [`Owner`], a
//! `Send + Sync` handle that ships closures to that thread and waits for the
//! answer. The value is built *on* the thread (the factory is `Send`, the value
//! need not be), and the thread ends when the last handle drops.

use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;

type Job<T> = Box<dyn FnOnce(&mut T) + Send>;

pub struct Owner<T: 'static> {
    tx: Mutex<Sender<Job<T>>>,
}

impl<T: 'static> Owner<T> {
    /// Start the thread (named `name`) and build the value on it.
    pub fn spawn(name: &str, make: impl FnOnce() -> T + Send + 'static) -> std::io::Result<Self> {
        let (tx, rx) = channel::<Job<T>>();
        std::thread::Builder::new().name(name.to_string()).spawn(move || {
            let mut value = make();
            while let Ok(job) = rx.recv() {
                job(&mut value);
            }
        })?;
        Ok(Self { tx: Mutex::new(tx) })
    }

    /// Queue `f` on the owning thread and return at once (for callers that must
    /// not wait, such as a connection callback). `false` if the thread is gone.
    pub fn post(&self, f: impl FnOnce(&mut T) + Send + 'static) -> bool {
        self.tx.lock().unwrap().send(Box::new(f)).is_ok()
    }

    /// Run `f` on the owning thread and return its result. `None` if the
    /// thread is gone (it panicked).
    pub fn with<R: Send + 'static>(&self, f: impl FnOnce(&mut T) -> R + Send + 'static) -> Option<R> {
        let (rtx, rrx) = channel();
        let job: Job<T> = Box::new(move |v| {
            let _ = rtx.send(f(v));
        });
        self.tx.lock().unwrap().send(job).ok()?;
        rrx.recv().ok()
    }
}
