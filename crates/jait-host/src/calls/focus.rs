//! `focus`: this client is looking at a Terminal (ADR 0011). Replaces its
//! previous focus, clears Needs you, and takes the size only when nobody
//! holds input.

use jait_proto::control::{Done, ErrorCode, RequestId, Response};

use crate::host::Ctx;
use crate::session::Session;

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId, terminal_id: String) -> Response {
    if !ctx.focus(&terminal_id, session) {
        return Response::err(id, ErrorCode::NotFound, "no such Terminal");
    }
    Response::ok(id, &Done {})
}
