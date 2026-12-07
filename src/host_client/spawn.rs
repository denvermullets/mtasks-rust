//! Finding and starting the dev Host child.

use std::path::{Path, PathBuf};

/// The Host binary sits next to the app binary in the build output
/// (`target/debug/JAIT` and `target/debug/jait-host`).
pub fn host_binary(app_exe: &Path) -> Option<PathBuf> {
    Some(app_exe.parent()?.join("jait-host"))
}

/// Start the dev Host. It resolves its own data directory and socket exactly as
/// the app does (`DataDir::resolve`), so a debug build never touches the
/// installed Host's. `kill_on_drop` stops it when the connection task ends.
pub fn start() -> Result<tokio::process::Child, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find the app binary: {e}"))?;
    let bin = host_binary(&exe).ok_or("cannot find the build output directory")?;
    if !bin.exists() {
        return Err(format!(
            "dev Host binary missing at {} (run `cargo build -p jait-host`)",
            bin.display()
        ));
    }
    tokio::process::Command::new(&bin)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", bin.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_binary_is_next_to_the_app() {
        assert_eq!(
            host_binary(Path::new("/b/target/debug/JAIT")),
            Some(PathBuf::from("/b/target/debug/jait-host"))
        );
    }
}
