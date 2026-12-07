//! Ingest throughput: a big burst of shell output must be parsed promptly.

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

use jait_host::live::{default_theme, DEFAULT_COLS, DEFAULT_ROWS};
use jait_term::engine::{Cmd, Engine, Tap, Wake};
use jait_term::SpawnConfig;

struct Count(Arc<AtomicUsize>);
impl Tap for Count {
    fn output(&mut self, b: &[u8]) {
        self.0.fetch_add(b.len(), Relaxed);
    }
    fn exited(&mut self) {}
}

fn run(script: &str, visible: bool, tap: bool) -> (Duration, usize) {
    let config = SpawnConfig {
        team: String::new(),
        cols: DEFAULT_COLS,
        rows: DEFAULT_ROWS,
        theme: default_theme(),
        cwd: None,
        program: Some(("/bin/sh".into(), vec!["-c".into(), script.into()])),
    };
    let n = Arc::new(AtomicUsize::new(0));
    let t: Option<Box<dyn Tap>> = tap.then(|| Box::new(Count(n.clone())) as Box<dyn Tap>);
    let start = Instant::now();
    let e = Engine::spawn_tapped(config, Arc::new(Wake::new(|| {})), t).unwrap();
    e.send(Cmd::Visible(visible));
    while !e.exited() && start.elapsed() < Duration::from_secs(120) {
        std::thread::sleep(Duration::from_millis(2));
    }
    // Wait for the owner to drain: a round trip through Inspect.
    let (tx, rx) = std::sync::mpsc::channel();
    e.send(Cmd::Inspect(Box::new(move |_| {
        let _ = tx.send(());
    })));
    let _ = rx.recv_timeout(Duration::from_secs(120));
    (start.elapsed(), n.load(Relaxed))
}

#[test]
fn seq_200000_is_ingested_quickly() {
    for (name, vis, tap) in [("app visible,no tap", true, false), ("host hidden,tap", false, true)] {
        let (d, bytes) = run("seq 1 200000", vis, tap);
        eprintln!("[THRU] {name}: {d:?} tapbytes={bytes}");
    }
    let (d, _) = run("seq 1 200000", false, true);
    assert!(d < Duration::from_secs(20), "seq 1 200000 took {d:?}");
}
