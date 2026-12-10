//! Roster on connect: full roster after hello, from the store, all Stopped.

use jait_host::host::Host;
use jait_host::store::terminals::{self, NewTerminal};
use jait_host::store::{self, DataDir};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, Event, RosterEntry, RosterResult, TerminalState};
use jait_proto::hello::Hello;

fn new(id: &str, name: &str, tab: &str, cwd: Option<&str>) -> NewTerminal {
    NewTerminal {
        id: id.into(),
        name: name.into(),
        tab_id: tab.into(),
        cwd: cwd.map(Into::into),
        start_label: None,
    }
}

#[tokio::test]
async fn a_new_client_gets_the_full_roster_with_a_revision() {
    let host = TestHost::start();
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    match c.next_event().await {
        Event::RosterFull { revision, terminals } => {
            assert!(revision >= 1);
            assert!(terminals.is_empty());
        }
        e => panic!("expected RosterFull, got {e:?}"),
    }
    let list = c.call(Call::List).await.result_as::<RosterResult>().unwrap();
    assert!(list.revision >= 1);
    host.shutdown().await;
}

#[tokio::test]
async fn after_a_restart_every_terminal_is_stopped_with_name_tab_and_cwd() {
    let dir = std::env::temp_dir().join(format!("jh-roster-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    {
        let conn = store::open(&DataDir::at(&dir)).unwrap();
        terminals::insert(&conn, &new("a", "alpha", "tab1", Some("/tmp/a"))).unwrap();
        terminals::insert(&conn, &new("b", "beta", "tab1", None)).unwrap();
    }
    let host = Host::start(DataDir::at(&dir)).unwrap();
    let mut c = TestClient::connect(host.socket_path()).await;
    c.hello(Hello::new(ClientKind::Desktop)).await;
    let Event::RosterFull { terminals: roster, .. } = c.next_event().await else {
        panic!("expected RosterFull")
    };
    let names: Vec<_> = roster.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["alpha", "beta"]);
    for e in &roster {
        assert_eq!(e.state, TerminalState::Stopped);
        assert_eq!(e.tab_id.as_deref(), Some("tab1"));
        assert!(!e.busy);
        assert!(e.input_holder.is_none());
    }
    let cwd = {
        let conn = host.ctx().db.lock().unwrap();
        terminals::get(&conn, "a").unwrap().unwrap().cwd
    };
    assert_eq!(cwd.as_deref(), Some("/tmp/a"));
    host.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_resume_hello_with_an_old_revision_gets_a_fresh_full_roster() {
    let host = TestHost::start();
    let mut c = TestClient::connect(host.socket_path()).await;
    let mut hello = Hello::new(ClientKind::Desktop);
    hello.roster_revision = Some(0);
    c.hello(hello).await;
    assert!(matches!(c.next_event().await, Event::RosterFull { .. }));
    host.shutdown().await;
}

#[tokio::test]
async fn later_changes_arrive_as_deltas_with_the_next_revision() {
    let host = TestHost::start();
    let mut c = TestClient::connect_as(&host, ClientKind::Desktop).await;
    let Event::RosterFull { revision, .. } = c.next_event().await else { panic!() };
    let entry = RosterEntry {
        terminal_id: "x".into(),
        name: "x".into(),
        tab_id: None,
        state: TerminalState::Idle,
        busy: false,
        input_holder: None,
        ended: None,
        need: None,
        sidebar: None,
        position: 0,
    };
    host.host().ctx().roster.upsert(entry.clone());
    match c.next_event().await {
        Event::RosterDelta { revision: r, upserted, removed } => {
            assert_eq!(r, revision + 1);
            assert_eq!(upserted, vec![entry]);
            assert!(removed.is_empty());
        }
        e => panic!("{e:?}"),
    }
    host.shutdown().await;
}
