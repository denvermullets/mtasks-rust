//! `stop_all`: end every Open Terminal's shell (local only). Records stay,
//! each Terminal shows Stopped, and the Host keeps serving (ADR 0008).

use jait_proto::control::{ClientKind, ErrorCode, RequestId, Response, StopAllResult};

use crate::host::Ctx;
use crate::session::Session;

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId) -> Response {
    if session.client != ClientKind::Desktop {
        return Response::err(id, ErrorCode::LocalOnly, "Terminals can only be stopped from this Mac");
    }
    let mut stopped = 0;
    for terminal in ctx.live.open_ids() {
        if ctx.stop_terminal(&terminal).await {
            stopped += 1;
        }
    }
    Response::ok(id, &StopAllResult { stopped })
}
