//! Finding and starting the app-owned Host child.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// Pid of the Host this process started (0 = none). Only a Host the app owns
/// is stopped on a Clean quit; one found already running is never touched.
static OWNED: AtomicU32 = AtomicU32::new(0);

/// How long a Clean quit waits for the child to stop its Terminals and exit.
/// The Host gives each shell up to 2 s after SIGHUP plus 5 s after SIGKILL
/// (in parallel), so anything shorter can SIGKILL it before it records the
/// clean exit and its Terminals come back crashed (JRST-873).
const STOP_WAIT: Duration = Duration::from_secs(8);

/// The Host binary sits next to the app binary in the build output
/// (`target/debug/JAIT` and `target/debug/jait-host`).
pub fn host_binary(app_exe: &Path) -> Option<PathBuf> {
    Some(app_exe.parent()?.join("jait-host"))
}

/// Start the Host as a child. It resolves its own data directory and socket exactly as
/// the app does (`DataDir::resolve`), so a debug build never touches the
/// installed Host's. `kill_on_drop` stops it when the connection task ends.
pub fn start() -> Result<tokio::process::Child, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find the app binary: {e}"))?;
    let bin = host_binary(&exe).ok_or("cannot find the build output directory")?;
    if !bin.exists() {
        return Err(format!(
            "Host binary missing at {} (run `cargo build -p jait-host`)",
            bin.display()
        ));
    }
    let child = tokio::process::Command::new(&bin)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", bin.display()))?;
    OWNED.store(child.id().unwrap_or(0), Ordering::SeqCst);
    Ok(child)
}

/// Whether this process started a Host that is still its child.
pub fn owns_host() -> bool {
    OWNED.load(Ordering::SeqCst) != 0
}

/// Stop the Host this app started, if any: SIGINT makes it close its Terminals
/// and exit cleanly (its Ctrl-C path); SIGKILL if it hasn't gone in `STOP_WAIT`.
/// Blocking, called once on a Clean quit.
pub fn stop_owned() {
    let pid = OWNED.swap(0, Ordering::SeqCst) as libc::pid_t;
    if pid <= 0 {
        return;
    }
    // SAFETY: plain signal and wait calls on a pid this process spawned.
    unsafe {
        libc::kill(pid, libc::SIGINT);
        let deadline = Instant::now() + STOP_WAIT;
        loop {
            let mut status = 0;
            // Reaped here, or already reaped by tokio (ECHILD): either way gone.
            if libc::waitpid(pid, &mut status, libc::WNOHANG) != 0 {
                return;
            }
            if Instant::now() >= deadline {
                libc::kill(pid, libc::SIGKILL);
                libc::waitpid(pid, &mut status, 0);
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Wait (blocking, bounded) until nothing accepts connections on `socket`.
/// Used after the Login Item's Host is told to stop, so the app does not
/// reconnect to it while it is going away. Ends as soon as it is gone.
pub fn wait_until_gone(socket: &Path, max: Duration) -> bool {
    let deadline = Instant::now() + max;
    while std::os::unix::net::UnixStream::connect(socket).is_ok() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_socket_is_already_gone() {
        assert!(wait_until_gone(Path::new("/nonexistent/jait-test.sock"), Duration::from_secs(1)));
    }

    #[test]
    fn host_binary_is_next_to_the_app() {
        assert_eq!(
            host_binary(Path::new("/b/target/debug/JAIT")),
            Some(PathBuf::from("/b/target/debug/jait-host"))
        );
    }
}
