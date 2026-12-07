//! `stop`: end one Terminal's shell and keep its record, Stopped (local only;
//! JRST-870). Closing a Tab uses it. A Busy Terminal needs `confirm`; without
//! it nothing changes and the client asks the person. The Terminal starts
//! again on its next Attach.

use jait_proto::control::{ClientKind, Done, ErrorCode, RequestId, Response};

use crate::host::Ctx;
use crate::session::Session;

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId, terminal_id: String, confirm: bool) -> Response {
    if session.client != ClientKind::Desktop {
        return Response::err(id, ErrorCode::LocalOnly, "Terminals can only be stopped from this Mac");
    }
    if ctx.roster.get(&terminal_id).is_none() {
        return Response::err(id, ErrorCode::NotFound, "no such Terminal");
    }
    if !confirm && ctx.is_busy(&terminal_id) {
        return Response::err(id, ErrorCode::NeedsConfirm, "busy");
    }
    // Already Stopped is fine: `stop_terminal` reports false and changes nothing.
    ctx.stop_terminal(&terminal_id).await;
    Response::ok(id, &Done {})
}
