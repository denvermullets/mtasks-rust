use jait_host::host::Host;
use jait_host::store::DataDir;
use jait_host::upgrade::{self, Upgrader};
use std::sync::Arc;

/// The real exec: replace this process with the binary at `path`, same arguments.
/// Returns only on failure.
fn exec_binary(path: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    Err(std::process::Command::new(path).args(std::env::args_os().skip(1)).exec())
}

fn main() {
    if std::env::args().skip(1).any(|a| a == "--version" || a == "-V") {
        println!("jait-host {}", jait_host::VERSION);
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    runtime.block_on(async {
        let host = match Host::start(DataDir::resolve()) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("jait-host: {e}");
                // Another Host already runs: a clean exit, so launchd (KeepAlive
                // only after a crash) doesn't restart this one in a loop.
                let already = matches!(
                    e,
                    jait_host::host::StartError::Bind(jait_host::socket::BindError::AlreadyRunning(_))
                );
                std::process::exit(if already { 0 } else { 1 });
            }
        };
        // Upgrade in place once a newer binary is in the bundle and no Terminal is Open (ADR 0008).
        let _upgrader = std::env::current_exe().ok().map(|exe| {
            Upgrader::spawn(host.ctx().clone(), upgrade::Config::new(exe, Arc::new(exec_binary)))
        });
        let _ = tokio::signal::ctrl_c().await;
        host.shutdown().await;
    });
}
