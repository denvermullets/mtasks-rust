//! `end_pairing`: the "Pair a phone" window closed, so its token dies now
//! rather than at its 5-minute expiry. Local socket only.

use jait_proto::control::{ClientKind, Done, ErrorCode, RequestId, Response};

use crate::host::Ctx;
use crate::session::Session;

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId) -> Response {
    if session.client != ClientKind::Desktop {
        return Response::err(id, ErrorCode::LocalOnly, "pairing can only be ended on this Mac");
    }
    ctx.pairing.void();
    Response::ok(id, &Done {})
}
