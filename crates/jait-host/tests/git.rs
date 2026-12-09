use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use jait_host::git_watch::{self, GIT_POLL};
use jait_host::store::tabs::{self, Tab};
use jait_host::testing::{TestClient, TestHost};
use jait_proto::control::{Call, ClientKind, CreateResult, Event, GitBar};

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("jrst807-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    // Canonical: the shell's folder comes back resolved (/private/var on macOS).
    d.canonicalize().unwrap()
}

fn repo(name: &str) -> PathBuf {
    let d = temp(name);
    git(&d, &["init", "-q", "-b", "main"]);
    std::fs::write(d.join("a.txt"), "one\n").unwrap();
    git(&d, &["add", "."]);
    git(&d, &["commit", "-q", "-m", "first"]);
    d
}

async fn setup(host: &TestHost, cwd: &Path) -> (TestClient, String) {
    {
        let db = host.host().ctx().db.lock().unwrap();
        tabs::replace_all(&db, &[Tab { id: "t1".into(), name: "t1".into(), team: None, project: None, cwd: None }]).unwrap();
    }
    host.host().ctx().live.set_program(Some(("/bin/sh".into(), vec!["-c".into(), "sleep 60".into()])));
    let mut c = TestClient::connect_as(host, ClientKind::Desktop).await;
    let id = c
        .call(Call::Create {
            tab_id: "t1".into(),
            name: "x".into(),
            cwd: Some(cwd.to_string_lossy().into()),
            team_id: None,
            project_id: None,
        })
        .await
        .result_as::<CreateResult>()
        .unwrap()
        .terminal_id;
    (c, id)
}

/// Drive the watcher (fake clock past the poll interval) until a Git event for
/// `id` satisfying `want` arrives.
async fn git_event(host: &TestHost, c: &mut TestClient, id: &str, want: impl Fn(&Option<GitBar>) -> bool) -> Option<GitBar> {
    let ctx = host.host().ctx();
    let end = Instant::now() + Duration::from_secs(20);
    let mut now = Instant::now();
    loop {
        now += GIT_POLL + Duration::from_millis(1);
        git_watch::tick(ctx, now).await;
        while let Some(e) = c.event_within(Duration::from_millis(50)).await {
            if let Event::Git { terminal_id, repo } = e {
                if terminal_id == id && want(&repo) {
                    return repo;
                }
            }
        }
        assert!(Instant::now() < end, "timed out waiting for a Git event");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn attaching_pushes_the_branch_and_a_commit_or_checkout_updates_it() {
    let dir = repo("repo");
    let host = TestHost::start();
    let (mut c, id) = setup(&host, &dir).await;
    c.call(Call::Attach { terminal_id: id.clone() }).await;

    let bar = git_event(&host, &mut c, &id, |r| r.is_some()).await.unwrap();
    assert_eq!(bar.branch.as_deref(), Some("main"));
    assert_eq!(bar.root, dir.to_string_lossy());
    assert_eq!((bar.staged, bar.modified, bar.untracked), (0, 0, 0));

    // An edit shows as modified.
    std::fs::write(dir.join("a.txt"), "two\n").unwrap();
    let bar = git_event(&host, &mut c, &id, |r| r.as_ref().is_some_and(|b| b.modified == 1)).await.unwrap();
    assert_eq!(bar.branch.as_deref(), Some("main"));

    // A commit clears it; a checkout changes the branch.
    git(&dir, &["commit", "-q", "-a", "-m", "second"]);
    git_event(&host, &mut c, &id, |r| r.as_ref().is_some_and(|b| b.modified == 0)).await;
    git(&dir, &["checkout", "-q", "-b", "feature"]);
    let bar = git_event(&host, &mut c, &id, |r| r.as_ref().is_some_and(|b| b.branch.as_deref() == Some("feature"))).await;
    assert!(bar.is_some());

    host.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_branch_lands_on_the_roster_row_and_follows_checkouts() {
    let dir = repo("rowbranch");
    let host = TestHost::start();
    let ctx = host.host().ctx();
    let (mut c, id) = setup(&host, &dir).await;
    let branch = || ctx.roster.get(&id).unwrap().sidebar.and_then(|s| s.branch);
    c.call(Call::Attach { terminal_id: id.clone() }).await;
    git_event(&host, &mut c, &id, |r| r.is_some()).await;
    assert_eq!(branch().as_deref(), Some("main"));

    git(&dir, &["checkout", "-q", "-b", "jrst-830-rows"]);
    git_event(&host, &mut c, &id, |r| r.as_ref().is_some_and(|b| b.branch.as_deref() == Some("jrst-830-rows"))).await;
    assert_eq!(branch().as_deref(), Some("jrst-830-rows"));
    // A status tick keeps the branch.
    jait_host::status::tick(ctx, Instant::now());
    assert_eq!(branch().as_deref(), Some("jrst-830-rows"));

    host.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_outside_a_repo_gets_a_no_repo_value() {
    let dir = temp("norepo");
    let host = TestHost::start();
    let (mut c, id) = setup(&host, &dir).await;
    c.call(Call::Attach { terminal_id: id.clone() }).await;
    let repo = git_event(&host, &mut c, &id, |_| true).await;
    assert_eq!(repo, None);
    assert_eq!(host.host().ctx().git.runs(), 0);
    host.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn git_never_runs_without_an_attached_client() {
    let dir = repo("detached");
    let host = TestHost::start();
    let ctx = host.host().ctx();
    let (mut c, id) = setup(&host, &dir).await;

    // Nothing attached yet: a Stopped Terminal costs nothing.
    let mut now = Instant::now();
    for _ in 0..3 {
        now += GIT_POLL * 2;
        git_watch::tick(ctx, now).await;
    }
    assert_eq!(ctx.git.runs(), 0);
    assert_eq!(ctx.git.tracked(), 0);

    // Attach, see one read, then detach: the Terminal stays Open but is not followed.
    c.call(Call::Attach { terminal_id: id.clone() }).await;
    git_event(&host, &mut c, &id, |r| r.is_some()).await;
    c.call(Call::Detach { terminal_id: id.clone() }).await;
    // The real watcher may have a tick (or the attach poke's resend) in flight
    // that listed the Terminal before the detach: let it land, and the next
    // pass forget the Terminal, before taking the count.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let runs = ctx.git.runs();
    assert!(runs >= 1);
    assert!(ctx.live.is_open(&id));
    for _ in 0..3 {
        now += GIT_POLL * 2;
        git_watch::tick(ctx, now).await;
    }
    tokio::time::sleep(Duration::from_millis(1500)).await; // the real watcher's tick
    assert_eq!(ctx.git.runs(), runs);
    assert_eq!(ctx.git.tracked(), 0);

    host.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
