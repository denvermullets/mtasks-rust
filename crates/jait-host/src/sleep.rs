//! Keep the Mac awake while any Terminal is Open (JRST-815, ADR 0008).
//!
//! A phone can only reach Open Terminals, so while one is Open the Host holds
//! an IOKit "prevent idle system sleep" assertion; with none Open it holds
//! nothing and an idle Host never keeps the Mac awake. The decision is pure
//! ([`should_hold`]); the OS call sits behind [`Assertions`] so tests never
//! take a real assertion. Driven from the Open/Stopped transitions
//! (`Ctx::terminals_opened` / `terminals_stopped`), never polled.

use std::sync::Mutex;

/// Hold the assertion exactly while at least one Terminal is Open.
pub fn should_hold(open_terminals: usize) -> bool {
    open_terminals > 0
}

/// The OS side: take and release one assertion.
pub trait Assertions: Send + Sync {
    /// Take the assertion; `None` if the OS refused. The id is handed back to `release`.
    fn take(&self) -> Option<u32>;
    fn release(&self, id: u32);
}

/// Holds at most one assertion, following [`should_hold`].
pub struct SleepGuard {
    backend: Mutex<Box<dyn Assertions>>,
    held: Mutex<Option<u32>>,
}

impl SleepGuard {
    pub fn new(backend: Box<dyn Assertions>) -> SleepGuard {
        SleepGuard { backend: Mutex::new(backend), held: Mutex::new(None) }
    }

    /// The real backend, except under tests (`MTASKS_TEST_DATA_DIR` set), which
    /// never take real assertions.
    pub fn system() -> SleepGuard {
        if std::env::var_os("MTASKS_TEST_DATA_DIR").is_some() {
            return SleepGuard::new(Box::new(NoAssertions));
        }
        SleepGuard::new(Box::new(IoKit))
    }

    /// Replace the backend (tests). Releases anything held through the old one.
    pub fn set_backend(&self, backend: Box<dyn Assertions>) {
        self.sync(0);
        *self.backend.lock().unwrap_or_else(|p| p.into_inner()) = backend;
    }

    /// Bring the assertion in line with how many Terminals are Open now.
    /// Idempotent: nothing happens when it already matches.
    pub fn sync(&self, open_terminals: usize) {
        let mut held = self.held.lock().unwrap_or_else(|p| p.into_inner());
        let backend = self.backend.lock().unwrap_or_else(|p| p.into_inner());
        match (should_hold(open_terminals), held.is_some()) {
            (true, false) => *held = backend.take(),
            (false, true) => {
                if let Some(id) = held.take() {
                    backend.release(id);
                }
            }
            _ => {}
        }
    }

    pub fn is_held(&self) -> bool {
        self.held.lock().unwrap_or_else(|p| p.into_inner()).is_some()
    }
}

impl Drop for SleepGuard {
    fn drop(&mut self) {
        self.sync(0);
    }
}

/// Takes nothing.
pub struct NoAssertions;

impl Assertions for NoAssertions {
    fn take(&self) -> Option<u32> {
        None
    }
    fn release(&self, _id: u32) {}
}

/// IOKit's `IOPMAssertionCreateWithName(PreventUserIdleSystemSleep)`.
pub struct IoKit;

#[cfg(target_os = "macos")]
mod ffi {
    use std::ffi::{c_char, c_void, CString};

    type CFStringRef = *const c_void;
    const LEVEL_ON: u32 = 255;
    const UTF8: u32 = 0x0800_0100;

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        fn IOPMAssertionCreateWithName(kind: CFStringRef, level: u32, name: CFStringRef, id: *mut u32) -> i32;
        fn IOPMAssertionRelease(id: u32) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithCString(alloc: *const c_void, s: *const c_char, enc: u32) -> CFStringRef;
        fn CFRelease(cf: *const c_void);
    }

    pub fn take(reason: &str) -> Option<u32> {
        let kind = CString::new("PreventUserIdleSystemSleep").ok()?;
        let name = CString::new(reason).ok()?;
        // SAFETY: valid NUL-terminated strings; the CFStrings are released after the call.
        unsafe {
            let k = CFStringCreateWithCString(std::ptr::null(), kind.as_ptr(), UTF8);
            let n = CFStringCreateWithCString(std::ptr::null(), name.as_ptr(), UTF8);
            let mut id = 0u32;
            let rc = if k.is_null() || n.is_null() { -1 } else { IOPMAssertionCreateWithName(k, LEVEL_ON, n, &mut id) };
            if !k.is_null() {
                CFRelease(k);
            }
            if !n.is_null() {
                CFRelease(n);
            }
            (rc == 0).then_some(id)
        }
    }

    pub fn release(id: u32) {
        // SAFETY: `id` came from a successful create.
        unsafe {
            IOPMAssertionRelease(id);
        }
    }
}

#[cfg(target_os = "macos")]
impl Assertions for IoKit {
    fn take(&self) -> Option<u32> {
        ffi::take("JAIT Host: Terminals are open")
    }
    fn release(&self, id: u32) {
        ffi::release(id)
    }
}

#[cfg(not(target_os = "macos"))]
impl Assertions for IoKit {
    fn take(&self) -> Option<u32> {
        None
    }
    fn release(&self, _id: u32) {}
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
    use std::sync::Arc;

    use super::*;

    #[derive(Default)]
    struct Counting {
        taken: AtomicU32,
        released: AtomicU32,
    }
    struct Fake(Arc<Counting>);
    impl Assertions for Fake {
        fn take(&self) -> Option<u32> {
            Some(self.0.taken.fetch_add(1, SeqCst) + 1)
        }
        fn release(&self, _id: u32) {
            self.0.released.fetch_add(1, SeqCst);
        }
    }

    fn guard() -> (SleepGuard, Arc<Counting>) {
        let c = Arc::new(Counting::default());
        (SleepGuard::new(Box::new(Fake(c.clone()))), c)
    }

    #[test]
    fn hold_exactly_while_something_is_open() {
        assert!(!should_hold(0));
        assert!(should_hold(1));
        assert!(should_hold(7));
    }

    #[test]
    fn takes_once_and_releases_once() {
        let (g, c) = guard();
        g.sync(0);
        assert_eq!((c.taken.load(SeqCst), c.released.load(SeqCst)), (0, 0));
        g.sync(1);
        g.sync(3);
        g.sync(2);
        assert!(g.is_held());
        assert_eq!((c.taken.load(SeqCst), c.released.load(SeqCst)), (1, 0));
        g.sync(0);
        g.sync(0);
        assert!(!g.is_held());
        assert_eq!((c.taken.load(SeqCst), c.released.load(SeqCst)), (1, 1));
        g.sync(1);
        assert_eq!(c.taken.load(SeqCst), 2);
    }

    #[test]
    fn dropping_releases() {
        let (g, c) = guard();
        g.sync(1);
        drop(g);
        assert_eq!(c.released.load(SeqCst), 1);
    }
}
