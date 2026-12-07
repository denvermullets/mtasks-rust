use jait_host::host::Host;
use jait_host::store::DataDir;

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
                std::process::exit(1);
            }
        };
        let _ = tokio::signal::ctrl_c().await;
        host.shutdown().await;
    });
}
