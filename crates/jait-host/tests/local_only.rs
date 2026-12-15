//! A device-kind client is refused every local-only call, and can still do the rest.

use jait_host::calls::is_local_only;
use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{
    Call, ClientKind, CreateResult, ErrorCode, ImportTerminal, Key, KeyEvent, Mods, Outcome, TabInfo,
};

fn local_only_calls() -> Vec<Call> {
    vec![
        Call::SetTabs { tabs: vec![TabInfo { id: "x".into(), name: "x".into(), team: None, project: None, cwd: None }] },
        Call::ForegroundPid { terminal_ids: vec!["t".into()] },
        Call::Import {
            terminals: vec![ImportTerminal {
                key: "k".into(),
                name: "n".into(),
                tab_id: "tab".into(),
                cwd: None,
                team_id: None,
                project_id: None,
            }],
        },
        Call::Retarget { start: None, old_cwd: None, new_cwd: None },
        Call::Reorder { terminal_id: "t".into(), index: 0 },
        Call::MoveToTab { terminal_id: "t".into(), tab_id: "tab".into() },
        Call::StopAll,
        Call::Stop { terminal_id: "t".into(), confirm: false },
        Call::RestartToUpdate { confirm: false },
        Call::BeginPairing,
        Call::ListDevices,
        Call::RemoveDevice { device_id: "d".into() },
        Call::Tailnet,
        Call::SetTheme {
            theme: jait_proto::control::ThemeInfo {
                fg: [0; 3],
                bg: [0; 3],
                cursor: [0; 3],
                selection: [0; 3],
                light: true,
                ansi: vec![[0; 3]; 16],
            },
        },
        Call::SetRails { host_id: "7".into(), token: "t".into(), base_url: "http://x".into() },
        Call::ClearRails {},
        Call::Rails {},
    ]
}

async fn device(host: &TestHost) -> TestClient {
    let mut c = TestClient::connect_as(host, ClientKind::Device).await;
    let _ = c.next_event().await; // RosterFull
    c
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_is_refused_every_local_only_call() {
    let host = TestHost::start();
    let mut c = device(&host).await;
    for call in local_only_calls() {
        assert!(is_local_only(&call), "{call:?}");
        let r = c.call(call.clone()).await;
        match r.outcome {
            Outcome::Err(e) => assert_eq!(e.code, ErrorCode::LocalOnly, "{call:?}"),
            other => panic!("{call:?} gave {other:?}"),
        }
    }
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_can_still_create_rename_attach_focus_type_and_close() {
    let host = TestHost::start();
    {
        let db = host.host().ctx().db.lock().unwrap();
        tabs::replace_all(&db, &[Tab { id: "tab".into(), name: "tab".into(), team: None, project: None, cwd: None }])
            .unwrap();
    }
    let mut c = device(&host).await;
    let r = c
        .call(Call::Create {
            tab_id: "tab".into(),
            name: "one".into(),
            cwd: None,
            team_id: None,
            project_id: None,
        })
        .await;
    let id = r.result_as::<CreateResult>().expect("create ok").terminal_id;
    let calls = vec![
        Call::Rename { terminal_id: id.clone(), name: "two".into() },
        Call::Attach { terminal_id: id.clone() },
        Call::Focus { terminal_id: id.clone() },
        Call::Key {
            terminal_id: id.clone(),
            key: KeyEvent { key: Key::Enter, mods: Mods::default(), text: None, option_as_alt: false },
        },
        Call::Detach { terminal_id: id.clone() },
        Call::Close { terminal_id: id.clone(), confirm: true },
    ];
    for call in calls {
        let r = c.call(call.clone()).await;
        assert!(matches!(r.outcome, Outcome::Ok(_)), "{call:?} gave {:?}", r.outcome);
    }
    host.shutdown().await;
}
