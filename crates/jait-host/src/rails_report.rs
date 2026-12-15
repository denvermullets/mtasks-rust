//! Tells Rails what the Host's Terminals are doing (ADR 0012), so a phone
//! hears "A Terminal needs you" through Rails' Live connection (ADR 0015)
//! even while it cannot reach the Host itself.
//!
//! One Host-wide task. It sleeps while the Host has no Rails registration
//! (`store::rails`, set by the desktop with `set_rails`). While it has one, it
//! feeds the roster, the Host's own `notify` events and the Mac's idle time
//! into [`reporter::decide`] and sends each report with
//! `PUT {base_url}/api/v1/hosts/{host_id}/state`, bearer `host` token.
//!
//! A failed send is retried with a capped backoff; its notify ids are kept.
//! A 401 or 404 means Rails no longer knows this Host or its token: the
//! registration is forgotten, and the desktop registers again on its next
//! connect.

use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use jait_proto::control::Event;
use jait_proto::hello::ProtocolVersion;
use tokio::sync::broadcast::error::RecvError;

use crate::host::Ctx;
use crate::reporter::{self, Decision, Inputs, ReportedTerminal, Status};
use crate::store::rails::{self, Registration};

const RETRY_FIRST: Duration = Duration::from_secs(2);
const RETRY_MAX: Duration = Duration::from_secs(60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// How one send ended.
enum Sent {
    Ok,
    /// Rails refused the token or does not know the Host.
    Gone(u16),
    /// Network trouble or a server error: try again later.
    Failed(String),
}

/// Start the reporter task. Holds the Host weakly.
pub fn spawn(ctx: &Arc<Ctx>) {
    let kick = ctx.rails_kick.clone();
    let events = ctx.events.subscribe();
    let weak = Arc::downgrade(ctx);
    tokio::spawn(run(weak, kick, events));
}

async fn run(weak: Weak<Ctx>, kick: Arc<tokio::sync::Notify>, mut events: tokio::sync::broadcast::Receiver<Event>) {
    let Ok(http) = reqwest::Client::builder().timeout(REQUEST_TIMEOUT).build() else {
        eprintln!("jait-host: no HTTP client; not reporting to Rails");
        return;
    };
    let start = Instant::now();
    let mut state = reporter::State::default();
    let mut seen: Option<Registration> = None;
    // Notify ids not yet folded into a kept `state`.
    let mut fresh: Vec<String> = Vec::new();
    let mut retry = RETRY_FIRST;

    loop {
        let wake_at = {
            let Some(ctx) = weak.upgrade() else { return };
            let reg = rails::get(&crate::locked(&ctx.db)).ok().flatten();
            if reg != seen {
                // A new (or no) registration starts from a first, full report.
                state = reporter::State::default();
                retry = RETRY_FIRST;
                seen = reg.clone();
            }
            match reg {
                None => {
                    fresh.clear();
                    None
                }
                Some(reg) => {
                    let now = start.elapsed().as_millis() as u64;
                    let inputs = inputs(&ctx, &reg, &fresh, now);
                    drop(ctx);
                    let (next, decision) = reporter::decide(&state, &inputs, now);
                    match decision {
                        Decision::Nothing => {
                            (state, retry) = (next, RETRY_FIRST);
                            fresh.clear();
                            reporter::heartbeat_due(&state).map(|ms| start + Duration::from_millis(ms))
                        }
                        Decision::Wait { until } => {
                            state = next;
                            fresh.clear();
                            Some(start + Duration::from_millis(until))
                        }
                        Decision::Send(report) => match send(&http, &reg, &report.to_json()).await {
                            Sent::Ok => {
                                (state, retry) = (next, RETRY_FIRST);
                                fresh.clear();
                                // Something may have changed during the send: decide again now.
                                Some(Instant::now())
                            }
                            Sent::Gone(code) => {
                                eprintln!("jait-host: Rails answered {code} for this Host; forgetting its registration");
                                if let Some(ctx) = weak.upgrade() {
                                    let db = crate::locked(&ctx.db);
                                    // Only the registration that failed: a newer one stays.
                                    if rails::get(&db).ok().flatten().as_ref() == Some(&reg) {
                                        let _ = rails::clear(&db);
                                    }
                                }
                                Some(Instant::now())
                            }
                            Sent::Failed(why) => {
                                // Keep the old state and the fresh ids: the next try resends them.
                                eprintln!("jait-host: reporting to Rails failed ({why}); retrying in {}s", retry.as_secs());
                                let at = Instant::now() + retry;
                                retry = (retry * 2).min(RETRY_MAX);
                                Some(at)
                            }
                        },
                    }
                }
            }
        };

        // Wait for the deadline, a registration change, or a Host event that matters.
        let sleep = async {
            match wake_at {
                Some(t) => tokio::time::sleep_until(t.into()).await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                _ = &mut sleep => break,
                _ = kick.notified() => break,
                ev = events.recv() => match ev {
                    Ok(Event::Notify { terminal_id, .. }) => {
                        if !fresh.contains(&terminal_id) {
                            fresh.push(terminal_id);
                        }
                        break;
                    }
                    Ok(Event::RosterFull { .. } | Event::RosterDelta { .. }) => break,
                    Ok(_) => continue,
                    Err(RecvError::Lagged(_)) => break,
                    Err(RecvError::Closed) => return,
                },
            }
        }
    }
}

fn inputs(ctx: &Ctx, reg: &Registration, fresh: &[String], now: u64) -> Inputs {
    let terminals = ctx
        .roster
        .snapshot()
        .terminals
        .into_iter()
        .map(|e| ReportedTerminal { id: e.terminal_id, state: e.state.into() })
        .collect();
    let last_input_at = crate::idle::since_last_input().map(|d| now.saturating_sub(d.as_millis() as u64));
    Inputs {
        host_id: reg.host_id.clone(),
        protocol: ProtocolVersion::CURRENT,
        status: Status::Online,
        terminals,
        notify: fresh.to_vec(),
        last_input_at,
    }
}

async fn send(http: &reqwest::Client, reg: &Registration, body: &str) -> Sent {
    let url = format!("{}/api/v1/hosts/{}/state", reg.base_url.trim_end_matches('/'), reg.host_id);
    let res = http
        .put(url)
        .bearer_auth(&reg.token)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::ACCEPT, "application/json")
        .body(body.to_string())
        .send()
        .await;
    match res {
        Ok(r) if r.status().is_success() => Sent::Ok,
        Ok(r) if matches!(r.status().as_u16(), 401 | 404) => Sent::Gone(r.status().as_u16()),
        Ok(r) => Sent::Failed(format!("HTTP {}", r.status().as_u16())),
        Err(e) => Sent::Failed(e.without_url().to_string()),
    }
}
