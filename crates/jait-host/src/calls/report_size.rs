//! `report_size`: the size this client shows a Terminal at. Stored per
//! client; the PTY follows it only while this client is the Input holder
//! (ADR 0011).

use jait_proto::control::{Done, ErrorCode, RequestId, Response};
use jait_proto::envelope::Size;

use crate::host::Ctx;
use crate::session::Session;

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId, terminal_id: String, size: Size) -> Response {
    if ctx.roster.get(&terminal_id).is_none() {
        return Response::err(id, ErrorCode::NotFound, "no such Terminal");
    }
    if size.cols == 0 || size.rows == 0 {
        return Response::err(id, ErrorCode::Invalid, "size must be at least 1x1");
    }
    ctx.report_size(&terminal_id, session, size);
    Response::ok(id, &Done {})
}
