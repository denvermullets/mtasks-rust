//! `restart_to_update`: stop every Open Terminal so the waiting Host upgrade can
//! run (local only, JRST-842, ADR 0008). The upgrade watcher sees the roster
//! empty out and execs the new binary; Terminals come back Stopped with their
//! names and Tabs and start on first show.

use jait_proto::control::{ClientKind, Done, ErrorCode, RequestId, Response, TerminalState};

use crate::host::Ctx;
use crate::session::Session;

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId, confirm: bool) -> Response {
    if session.client != ClientKind::Desktop {
        return Response::err(id, ErrorCode::LocalOnly, "Terminals can only be restarted from this Mac");
    }
    if !ctx.is_update_waiting() {
        return Response::err(id, ErrorCode::Refused, "no update is waiting");
    }
    let open: Vec<String> = ctx
        .roster
        .snapshot()
        .terminals
        .into_iter()
        .filter(|t| t.state != TerminalState::Stopped)
        .map(|t| t.terminal_id)
        .collect();
    if !confirm && open.iter().any(|t| ctx.is_busy(t)) {
        return Response::err(id, ErrorCode::NeedsConfirm, "busy");
    }
    for terminal in ctx.live.open_ids() {
        ctx.stop_terminal(&terminal).await;
    }
    Response::ok(id, &Done {})
}
