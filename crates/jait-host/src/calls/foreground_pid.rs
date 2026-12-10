//! `foreground_pid`: the foreground process of each requested Open Terminal
//! (local only), for the desktop's Claude watcher (ADR 0007).

use jait_proto::control::{
    ClientKind, ErrorCode, ForegroundEntry, ForegroundPidResult, RequestId, Response,
};

use crate::host::Ctx;
use crate::session::Session;

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId, terminal_ids: Vec<String>) -> Response {
    if session.client != ClientKind::Desktop {
        return Response::err(id, ErrorCode::LocalOnly, "foreground processes can only be read from this Mac");
    }
    let terminals = terminal_ids
        .into_iter()
        .map(|terminal_id| {
            let pid = ctx.live.with_running(&terminal_id, |r| r.engine.foreground_pgid()).flatten();
            ForegroundEntry { terminal_id, pid }
        })
        .collect();
    Response::ok(id, &ForegroundPidResult { terminals })
}
