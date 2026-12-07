//! `detach`: stop streaming a Terminal to this client. Never stops the Terminal.

use jait_proto::control::{Done, ErrorCode, RequestId, Response};

use crate::host::Ctx;
use crate::session::Session;

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId, terminal_id: String) -> Response {
    if ctx.roster.get(&terminal_id).is_none() {
        return Response::err(id, ErrorCode::NotFound, "no such Terminal");
    }
    ctx.live.detach(&terminal_id, session.id);
    Response::ok(id, &Done {})
}
