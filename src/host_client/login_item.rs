//! Registering the Host as a per-user Login Item (ADR 0008, JRST-835).
//!
//! The decision (asked yet? what answer? register or run a child?) is plain
//! and tested here. The one call into macOS, `SMAppService`, sits behind
//! [`LoginItems`] so tests never register anything. Unbundled and debug builds
//! never reach the real implementation: [`startup`] answers `Off` or
//! `SpawnChild` for them.

use std::path::Path;

/// File name of the agent's launchd plist inside the bundle, under
/// `Contents/Library/LaunchAgents/` (`resources/`, copied by build-release.sh).
pub const PLIST_NAME: &str = "com.jait.desktop.host.plist";

/// The user's remembered answer to "keep Terminals running in the background?".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Unasked,
    Allowed,
    Declined,
}

impl Answer {
    /// From the config field: `None` means never asked.
    pub fn from_config(value: Option<bool>) -> Answer {
        match value {
            None => Answer::Unasked,
            Some(true) => Answer::Allowed,
            Some(false) => Answer::Declined,
        }
    }
}

/// What the app does about the Host at the moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Startup {
    /// No Host: Terminals stay local (an unbundled build without the dev switch).
    Off,
    /// Ask the one-time question before the first Terminal.
    Ask,
    /// Register the Login Item (idempotent) and connect to it.
    Register,
    /// Run the Host as a child of the app and stop it on a Clean quit
    /// (the dev switch, and "Not now", JRST-836).
    SpawnChild,
}

/// What to do when nothing is listening on the Host socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Absent {
    /// Start the Host as the app's own child (stopped on a Clean quit).
    SpawnChild,
    /// Register the Login Item and wait for launchd to start it.
    Register,
}

/// Pure: the action for an absent Host, given the startup mode. `Off` and
/// `Ask` never run the connection task, so they have no action.
pub fn when_absent(startup: Startup) -> Option<Absent> {
    match startup {
        Startup::SpawnChild => Some(Absent::SpawnChild),
        Startup::Register => Some(Absent::Register),
        Startup::Off | Startup::Ask => None,
    }
}

/// What follows a registration attempt (ADR 0008). A Login Item the user
/// turned off in System Settings reads as awaiting approval: the app then
/// runs the Host itself, only while it is open, instead of leaving none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AfterRegister {
    Connect,
    SpawnChild,
    Fail(String),
}

pub fn after_register(r: Registered) -> AfterRegister {
    match r {
        Registered::Yes => AfterRegister::Connect,
        Registered::NeedsApproval => AfterRegister::SpawnChild,
        Registered::Failed(why) => AfterRegister::Fail(why),
    }
}

/// A release build running from inside a `.app` bundle may register.
pub fn is_bundled(exe: &Path) -> bool {
    !cfg!(debug_assertions)
        && exe.ancestors().any(|a| a.extension().is_some_and(|e| e == "app"))
        && exe.parent().and_then(Path::file_name).is_some_and(|d| d == "MacOS")
}

/// Pure decision. `dev_switch` is `JAIT_DEV_HOST` (debug builds only).
pub fn startup(bundled: bool, dev_switch: bool, answer: Answer) -> Startup {
    if dev_switch {
        return Startup::SpawnChild;
    }
    if !bundled {
        return Startup::Off;
    }
    match answer {
        Answer::Unasked => Startup::Ask,
        Answer::Allowed => Startup::Register,
        Answer::Declined => Startup::SpawnChild,
    }
}

/// Whether this process is a bundled release build (may have a Login Item).
pub fn bundled_now() -> bool {
    std::env::current_exe().is_ok_and(|e| is_bundled(&e))
}

/// [`startup`] for this process.
pub fn startup_now(answer: Answer) -> Startup {
    let bundled = std::env::current_exe().is_ok_and(|e| is_bundled(&e));
    startup(bundled, super::enabled(), answer)
}

/// What macOS says about the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    NotRegistered,
    Enabled,
    /// The user must allow it in System Settings, Login Items.
    RequiresApproval,
    NotFound,
}

/// The seam over `SMAppService`.
pub trait LoginItems {
    fn status(&self) -> Status;
    /// Register the agent; returns the status afterwards.
    fn register(&self) -> Result<Status, String>;
    /// Unregister the agent (macOS stops it); returns the status afterwards.
    fn unregister(&self) -> Result<Status, String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Registered {
    Yes,
    /// Registered, but macOS wants the user's approval before it runs.
    NeedsApproval,
    Failed(String),
}

/// Make sure the agent is registered. Already-enabled and awaiting-approval
/// agents are left alone: registering again would only repeat the notice.
pub fn ensure_registered(items: &dyn LoginItems) -> Registered {
    match items.status() {
        Status::Enabled => Registered::Yes,
        Status::RequiresApproval => Registered::NeedsApproval,
        Status::NotRegistered | Status::NotFound => match items.register() {
            Ok(Status::Enabled) => Registered::Yes,
            Ok(Status::RequiresApproval) => Registered::NeedsApproval,
            Ok(other) => Registered::Failed(format!("macOS reported the Login Item as {other:?}")),
            Err(e) => Registered::Failed(e),
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unregistered {
    Yes,
    Failed(String),
}

/// Make sure the agent is not registered. Nothing registered means nothing to
/// do; otherwise unregister, and anything but a clean "off" is a failure.
pub fn ensure_unregistered(items: &dyn LoginItems) -> Unregistered {
    match items.status() {
        Status::NotRegistered | Status::NotFound => Unregistered::Yes,
        Status::Enabled | Status::RequiresApproval => match items.unregister() {
            Ok(Status::NotRegistered | Status::NotFound) => Unregistered::Yes,
            Ok(other) => Unregistered::Failed(format!("macOS reported the Login Item as {other:?}")),
            Err(e) => Unregistered::Failed(e),
        },
    }
}

/// Whether this process may touch the real Login Item: a bundled release
/// build, never the dev switch, never a test run.
#[cfg(target_os = "macos")]
fn may_touch() -> bool {
    std::env::current_exe().is_ok_and(|e| is_bundled(&e)) && !super::enabled()
}

/// Unregister through the real `SMAppService` (same guard as [`register_now`]).
pub fn unregister_now() -> Unregistered {
    #[cfg(target_os = "macos")]
    {
        if may_touch() {
            return ensure_unregistered(&SmAppService);
        }
    }
    Unregistered::Failed("not a bundled release build; no Login Item to unregister".into())
}

/// What macOS says about the Login Item now; `None` when this process is not
/// allowed to have one (dev and unbundled builds).
pub fn status_now() -> Option<Status> {
    #[cfg(target_os = "macos")]
    {
        if may_touch() {
            return Some(SmAppService.status());
        }
    }
    None
}

/// Register through the real `SMAppService`. Refuses unless [`startup_now`]
/// says this process may register, so a stray call from a dev run does nothing.
pub fn register_now() -> Registered {
    #[cfg(target_os = "macos")]
    {
        if may_touch() {
            return ensure_registered(&SmAppService);
        }
    }
    Registered::Failed("not a bundled release build; no Login Item registered".into())
}

/// The real `SMAppService` (macOS 13+). Only used by [`register_now`].
#[cfg(target_os = "macos")]
struct SmAppService;

#[cfg(target_os = "macos")]
mod sm {
    use super::{Status, PLIST_NAME};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{msg_send, msg_send_id};
    use objc2_foundation::NSString;

    #[link(name = "ServiceManagement", kind = "framework")]
    extern "C" {}

    pub fn service() -> Result<Retained<AnyObject>, String> {
        let class = AnyClass::get("SMAppService").ok_or("SMAppService needs macOS 13 or later")?;
        let name = NSString::from_str(PLIST_NAME);
        let svc: Option<Retained<AnyObject>> =
            unsafe { msg_send_id![class, agentServiceWithPlistName: &*name] };
        svc.ok_or_else(|| "macOS has no Login Item for the Host".to_string())
    }

    pub fn status(svc: &AnyObject) -> Status {
        let raw: isize = unsafe { msg_send![svc, status] };
        match raw {
            0 => Status::NotRegistered,
            1 => Status::Enabled,
            2 => Status::RequiresApproval,
            _ => Status::NotFound,
        }
    }

    pub fn unregister(svc: &AnyObject) -> Result<(), String> {
        let mut err: Option<Retained<AnyObject>> = None;
        let ok: bool = unsafe { msg_send![svc, unregisterAndReturnError: &mut err] };
        if ok {
            return Ok(());
        }
        Err(match err {
            Some(e) => {
                let text: Retained<NSString> = unsafe { msg_send_id![&*e, localizedDescription] };
                text.to_string()
            }
            None => "unregistering the Login Item failed".to_string(),
        })
    }

    pub fn register(svc: &AnyObject) -> Result<(), String> {
        let mut err: Option<Retained<AnyObject>> = None;
        let ok: bool = unsafe { msg_send![svc, registerAndReturnError: &mut err] };
        if ok {
            return Ok(());
        }
        Err(match err {
            Some(e) => {
                let text: Retained<NSString> = unsafe { msg_send_id![&*e, localizedDescription] };
                text.to_string()
            }
            None => "registering the Login Item failed".to_string(),
        })
    }
}

#[cfg(target_os = "macos")]
impl LoginItems for SmAppService {
    fn status(&self) -> Status {
        sm::service().map_or(Status::NotFound, |s| sm::status(&s))
    }

    fn register(&self) -> Result<Status, String> {
        let svc = sm::service()?;
        sm::register(&svc)?;
        Ok(sm::status(&svc))
    }

    fn unregister(&self) -> Result<Status, String> {
        let svc = sm::service()?;
        sm::unregister(&svc)?;
        Ok(sm::status(&svc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::path::PathBuf;

    #[test]
    fn answers_map_from_the_config_field() {
        assert_eq!(Answer::from_config(None), Answer::Unasked);
        assert_eq!(Answer::from_config(Some(true)), Answer::Allowed);
        assert_eq!(Answer::from_config(Some(false)), Answer::Declined);
    }

    #[test]
    fn unbundled_builds_never_ask_or_register() {
        for a in [Answer::Unasked, Answer::Allowed, Answer::Declined] {
            assert_eq!(startup(false, false, a), Startup::Off);
        }
    }

    #[test]
    fn dev_switch_runs_a_child_whatever_was_answered() {
        for a in [Answer::Unasked, Answer::Allowed, Answer::Declined] {
            assert_eq!(startup(false, true, a), Startup::SpawnChild);
            assert_eq!(startup(true, true, a), Startup::SpawnChild);
        }
    }

    #[test]
    fn bundled_asks_once_then_follows_the_answer() {
        assert_eq!(startup(true, false, Answer::Unasked), Startup::Ask);
        assert_eq!(startup(true, false, Answer::Allowed), Startup::Register);
        assert_eq!(startup(true, false, Answer::Declined), Startup::SpawnChild);
    }

    #[test]
    fn only_a_release_binary_inside_an_app_bundle_is_bundled() {
        let inside = PathBuf::from("/Applications/JAIT.app/Contents/MacOS/JAIT");
        assert_eq!(is_bundled(&inside), !cfg!(debug_assertions));
        assert!(!is_bundled(Path::new("/work/target/release/JAIT")));
        assert!(!is_bundled(Path::new("/work/target/debug/JAIT")));
        assert!(!is_bundled(Path::new("/x/JAIT.app/Contents/Resources/JAIT")));
    }

    #[test]
    fn a_test_run_never_registers() {
        // Cargo test binaries are neither bundled nor release-in-an-app.
        assert!(matches!(register_now(), Registered::Failed(_)));
    }

    struct Fake {
        status: Cell<Status>,
        after: Result<Status, String>,
        registered: Cell<u32>,
        unregistered: Cell<u32>,
    }

    impl Fake {
        fn new(status: Status, after: Result<Status, String>) -> Fake {
            Fake { status: Cell::new(status), after, registered: Cell::new(0), unregistered: Cell::new(0) }
        }
    }

    impl LoginItems for Fake {
        fn status(&self) -> Status {
            self.status.get()
        }
        fn register(&self) -> Result<Status, String> {
            self.registered.set(self.registered.get() + 1);
            self.after.clone()
        }
        fn unregister(&self) -> Result<Status, String> {
            self.unregistered.set(self.unregistered.get() + 1);
            self.after.clone()
        }
    }

    #[test]
    fn registers_when_not_yet_registered() {
        let f = Fake::new(Status::NotRegistered, Ok(Status::Enabled));
        assert_eq!(ensure_registered(&f), Registered::Yes);
        assert_eq!(f.registered.get(), 1);
    }

    #[test]
    fn an_enabled_agent_is_left_alone() {
        let f = Fake::new(Status::Enabled, Ok(Status::Enabled));
        assert_eq!(ensure_registered(&f), Registered::Yes);
        assert_eq!(f.registered.get(), 0);
    }

    #[test]
    fn an_agent_awaiting_approval_is_not_registered_again() {
        let f = Fake::new(Status::RequiresApproval, Ok(Status::Enabled));
        assert_eq!(ensure_registered(&f), Registered::NeedsApproval);
        assert_eq!(f.registered.get(), 0);
        let g = Fake::new(Status::NotRegistered, Ok(Status::RequiresApproval));
        assert_eq!(ensure_registered(&g), Registered::NeedsApproval);
    }

    #[test]
    fn failures_carry_the_reason() {
        let f = Fake::new(Status::NotFound, Err("boom".into()));
        assert_eq!(ensure_registered(&f), Registered::Failed("boom".into()));
        let g = Fake::new(Status::NotRegistered, Ok(Status::NotFound));
        assert!(matches!(ensure_registered(&g), Registered::Failed(_)));
    }

    #[test]
    fn absent_host_action_follows_startup() {
        assert_eq!(when_absent(Startup::SpawnChild), Some(Absent::SpawnChild));
        assert_eq!(when_absent(Startup::Register), Some(Absent::Register));
        assert_eq!(when_absent(Startup::Ask), None);
        assert_eq!(when_absent(Startup::Off), None);
    }

    #[test]
    fn not_now_spawns_a_child_in_a_bundled_build() {
        assert_eq!(startup(true, false, Answer::Declined), Startup::SpawnChild);
    }

    #[test]
    fn a_login_item_turned_off_falls_back_to_a_child() {
        assert_eq!(after_register(Registered::Yes), AfterRegister::Connect);
        assert_eq!(after_register(Registered::NeedsApproval), AfterRegister::SpawnChild);
        assert_eq!(after_register(Registered::Failed("x".into())), AfterRegister::Fail("x".into()));
    }

    #[test]
    fn unregisters_an_enabled_agent() {
        let f = Fake::new(Status::Enabled, Ok(Status::NotRegistered));
        assert_eq!(ensure_unregistered(&f), Unregistered::Yes);
        assert_eq!(f.unregistered.get(), 1);
    }

    #[test]
    fn unregistering_an_agent_awaiting_approval_clears_it() {
        let f = Fake::new(Status::RequiresApproval, Ok(Status::NotRegistered));
        assert_eq!(ensure_unregistered(&f), Unregistered::Yes);
        assert_eq!(f.unregistered.get(), 1);
    }

    #[test]
    fn nothing_registered_is_left_alone() {
        let f = Fake::new(Status::NotRegistered, Ok(Status::NotRegistered));
        assert_eq!(ensure_unregistered(&f), Unregistered::Yes);
        assert_eq!(f.unregistered.get(), 0);
    }

    #[test]
    fn unregister_failures_carry_the_reason() {
        let f = Fake::new(Status::Enabled, Err("nope".into()));
        assert_eq!(ensure_unregistered(&f), Unregistered::Failed("nope".into()));
        let g = Fake::new(Status::Enabled, Ok(Status::Enabled));
        assert!(matches!(ensure_unregistered(&g), Unregistered::Failed(_)));
    }

    #[test]
    fn a_test_run_never_unregisters_and_has_no_status() {
        assert!(matches!(unregister_now(), Unregistered::Failed(_)));
        assert_eq!(status_now(), None);
    }
}
