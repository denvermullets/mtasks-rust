//! After a crash the roster marks Terminals that were Open (ADR 0008, JRST-844).
//! A crash is simulated by dropping the Host without `shutdown()`.

use std::time::Duration;

use jait_host::host::{Host, StartError};
use jait_host::store::terminals::{self, NewTerminal};
use jait_host::store::{self, DataDir};
use jait_proto::control::{EndedReason, RosterEntry};

fn dir(name: &str) -> DataDir {
    DataDir::at(std::env::temp_dir().join(format!("jh-crash-{}-{name}", std::process::id())))
}

fn seed(d: &DataDir, ids: &[&str]) {
    let conn = store::open(d).unwrap();
    for id in ids {
        let t = NewTerminal {
            id: (*id).into(),
            name: (*id).into(),
            tab_id: "tab".into(),
            cwd: None,
            start_label: None,
        };
        terminals::insert(&conn, &t).unwrap();
    }
}

/// Start again once the previous Host's task has released the lock.
async fn restart(d: &DataDir) -> Host {
    for _ in 0..100 {
        match Host::start(d.clone()) {
            Ok(h) => return h,
            Err(StartError::Bind(_)) => tokio::time::sleep(Duration::from_millis(50)).await,
            Err(e) => panic!("{e}"),
        }
    }
    panic!("old Host never released the socket");
}

fn ended(host: &Host) -> Vec<(String, Option<EndedReason>)> {
    host.ctx().roster.snapshot().terminals.into_iter().map(|e: RosterEntry| (e.terminal_id, e.ended)).collect()
}

#[tokio::test]
async fn a_crash_marks_the_open_terminals_and_not_the_stopped_ones() {
    let d = dir("crash");
    let _ = std::fs::remove_dir_all(d.path());
    seed(&d, &["a", "b", "c", "d"]);
    let host = restart(&d).await;
    host.ctx().terminals_opened(&["a", "b", "c"]).unwrap();
    host.ctx().terminals_stopped(&["c"]).unwrap();
    drop(host); // no clean shutdown
    let host = restart(&d).await;
    let marks = ended(&host);
    let crashed = Some(EndedReason::HostCrashed);
    assert_eq!(
        marks,
        vec![("a".into(), crashed), ("b".into(), crashed), ("c".into(), None), ("d".into(), None)]
    );

    // Starting a marked Terminal clears its mark, as a roster delta.
    let rev = host.ctx().roster.revision();
    host.ctx().terminals_opened(&["a"]).unwrap();
    assert_eq!(host.ctx().roster.revision(), rev + 1);
    assert_eq!(host.ctx().roster.get("a").unwrap().ended, None);
    assert_eq!(host.ctx().roster.get("b").unwrap().ended, crashed);

    // The marks survive another crash, and the restarted Terminal is marked again.
    drop(host);
    let host = restart(&d).await;
    assert_eq!(
        ended(&host),
        vec![("a".into(), crashed), ("b".into(), crashed), ("c".into(), None), ("d".into(), None)]
    );
    host.shutdown().await;
    let _ = std::fs::remove_dir_all(d.path());
}

#[tokio::test]
async fn a_clean_exit_marks_none() {
    let d = dir("clean");
    let _ = std::fs::remove_dir_all(d.path());
    seed(&d, &["a", "b"]);
    let host = restart(&d).await;
    host.ctx().terminals_opened(&["a", "b"]).unwrap();
    host.shutdown().await;
    let host = restart(&d).await;
    assert!(ended(&host).iter().all(|(_, e)| e.is_none()));
    host.shutdown().await;
    let _ = std::fs::remove_dir_all(d.path());
}

#[tokio::test]
async fn starting_a_terminal_with_no_crash_changes_nothing_in_the_roster() {
    let d = dir("noop");
    let _ = std::fs::remove_dir_all(d.path());
    seed(&d, &["a"]);
    let host = restart(&d).await;
    let rev = host.ctx().roster.revision();
    host.ctx().terminals_opened(&["a"]).unwrap();
    assert_eq!(host.ctx().roster.revision(), rev);
    host.shutdown().await;
    let _ = std::fs::remove_dir_all(d.path());
}
