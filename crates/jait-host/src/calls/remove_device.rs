//! `remove_device`: delete a Paired device and end its live connections at once
//! (ADR 0010, JRST-857). Local socket only (see `is_local_only`).

use jait_proto::control::{Done, ErrorCode, RequestId, Response};

use crate::host::Ctx;

pub async fn handle(ctx: &Ctx, id: RequestId, device_id: String) -> Response {
    if ctx.remove_device(&device_id) {
        Response::ok(id, &Done {})
    } else {
        Response::err(id, ErrorCode::NotFound, "no such device")
    }
}
