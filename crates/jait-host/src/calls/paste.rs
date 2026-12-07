//! `paste`: text from a client. The Terminal's emulator wraps it in
//! bracketed-paste markers only while the program turned that mode on.
//!
//! Hook for JRST-800 (Input holder): check `session` here before forwarding.

use jait_proto::control::{Done, ErrorCode, RequestId, Response};
use jait_term::engine::Cmd;

use crate::host::Ctx;
use crate::session::Session;

pub async fn handle(ctx: &Ctx, _session: &Session, id: RequestId, terminal_id: String, text: String) -> Response {
    if ctx.roster.get(&terminal_id).is_none() {
        return Response::err(id, ErrorCode::NotFound, "no such Terminal");
    }
    // Encoded on the owner thread against the mode as of that moment.
    match ctx.live.with_running(&terminal_id, |run| run.engine.send(Cmd::Paste(text))) {
        Some(()) => Response::ok(id, &Done {}),
        None => Response::err(id, ErrorCode::Refused, "Terminal is stopped"),
    }
}
