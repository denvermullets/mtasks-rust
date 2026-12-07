//! Control-call dispatch: one `match` arm per [`Call`] variant.
//!
//! To add a call (jait-proto `control`: variant on `Call`, result struct):
//! 1. create `src/calls/<name>.rs` with
//!    `pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId, <fields>) -> Response`
//!    (build it with `Response::ok(id, &result)` or `Response::err(id, ErrorCode::.., msg)`);
//! 2. add `mod <name>;` below and one arm in [`dispatch`];
//! 3. test it through `crate::testing` (see `tests/hello.rs` for the pattern).
//!
//! Handlers run inline on the connection task, in request order per connection.

use jait_proto::control::{Call, ErrorCode, Request, Response};

mod begin_pairing;
mod import;

use crate::host::Ctx;
use crate::session::Session;

/// Answer one request. Every request gets exactly one response with its id.
pub async fn dispatch(ctx: &Ctx, session: &Session, req: Request) -> Response {
    match req.call {
        Call::BeginPairing => begin_pairing::handle(ctx, session, req.id).await,
        Call::Import { terminals } => import::handle(ctx, session, req.id, terminals).await,
        Call::List => Response::ok(req.id, &ctx.roster.snapshot()),
        // `Unknown` never reaches dispatch (decode ignores it).
        _ => Response::err(req.id, ErrorCode::Invalid, "unsupported call"),
    }
}
