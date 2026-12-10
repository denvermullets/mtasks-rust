//! `tailnet`: report whether devices can reach the Host through Tailscale
//! (JRST-850). Local socket only. While unavailable it also asks the Host to
//! try again, so starting Tailscale later needs no Host restart.

use jait_proto::control::{RequestId, Response, TailnetResult};

use crate::host::Ctx;
use crate::session::Session;

pub async fn handle(ctx: &Ctx, _session: &Session, id: RequestId) -> Response {
    let state = ctx.tailnet.state();
    ctx.tailnet.retry();
    Response::ok(id, &TailnetResult { state })
}
