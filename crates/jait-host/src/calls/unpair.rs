//! `unpair`: a Paired device removes its own row (ADR 0010, JRST-858). Open to
//! devices, never takes an id: it can only remove itself. The connection closes
//! right after this answer is sent.

use jait_proto::control::{Done, ErrorCode, RequestId, Response};

use crate::host::Ctx;
use crate::session::Session;

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId) -> Response {
    let Some(device_id) = &session.device_id else {
        return Response::err(id, ErrorCode::Invalid, "only a paired device can unpair itself");
    };
    // `remove_device` signals the session's kill switch; the connection loop
    // sends this answer first and closes on its next turn.
    ctx.remove_device(device_id);
    Response::ok(id, &Done {})
}
