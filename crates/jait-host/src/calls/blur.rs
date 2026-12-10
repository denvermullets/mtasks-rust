//! `blur`: this client looks at no Terminal any more (ADR 0011). Clears its
//! focus so banners can fire; holder and sizes are untouched.

use jait_proto::control::{Done, RequestId, Response};

use crate::host::Ctx;
use crate::session::Session;

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId) -> Response {
    ctx.blur(session);
    Response::ok(id, &Done {})
}
