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

/// Resolves on Ctrl-C (SIGINT) or SIGTERM (a launchd stop): both are a clean exit.
/// `term` is registered before the Host starts so an early SIGTERM is not lost.
async fn stop_signal(mut term: Option<tokio::signal::unix::Signal>) {
    match term.as_mut() {
        Some(term) => {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
        }
        None => {
            let _ = tokio::signal::ctrl_c().await;
        }
    }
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
        let term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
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
        stop_signal(term).await;
        host.shutdown().await;
    });
}
