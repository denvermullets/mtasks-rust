//! `approve_pairing` / `deny_pairing`: the owner's answer to a device waiting
//! for approval (JRST-853, ADR 0010). Local socket only (see `is_local_only`).
//! The waiting connection does the rest: issue the secret and admit, or close.

use jait_proto::control::{ClientKind, Done, ErrorCode, RequestId, Response};

use crate::host::Ctx;
use crate::session::Session;

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId, pairing_id: String, approve: bool) -> Response {
    if session.client != ClientKind::Desktop {
        return Response::err(id, ErrorCode::LocalOnly, "pairing can only be approved on this Mac");
    }
    if ctx.pairing.resolve(&pairing_id, approve) {
        Response::ok(id, &Done {})
    } else {
        Response::err(id, ErrorCode::NotFound, "no device is waiting under that id")
    }
}
