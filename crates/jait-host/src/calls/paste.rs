//! `paste`: text from a client. The Terminal's emulator wraps it in
//! bracketed-paste markers only while the program turned that mode on.
//!
//! Typing makes the sender the Input holder (JRST-800).

use jait_proto::control::{Done, ErrorCode, RequestId, Response};
use jait_term::engine::Cmd;

use crate::host::Ctx;
use crate::session::Session;

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId, terminal_id: String, text: String) -> Response {
    if ctx.roster.get(&terminal_id).is_none() {
        return Response::err(id, ErrorCode::NotFound, "no such Terminal");
    }
    // The sender is now the Input holder; the PTY follows its size (JRST-800).
    ctx.take_input(&terminal_id, session);
    // Encoded on the owner thread against the mode as of that moment.
    match ctx.live.with_running(&terminal_id, |run| run.engine.send(Cmd::Paste(text))) {
        Some(()) => Response::ok(id, &Done {}),
        None => Response::err(id, ErrorCode::Refused, "Terminal is stopped"),
    }
}
