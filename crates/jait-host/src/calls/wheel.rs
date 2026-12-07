//! `wheel`: wheel or trackpad movement from a client. The emulator decides
//! what it means (mouse report, arrow keys on the alternate screen, or the
//! Host's own scrollback), on the owner thread with the current modes.
//!
//! Hook for JRST-800 (Input holder): check `session` here before forwarding.

use jait_proto::control::{Done, ErrorCode, RequestId, Response, WheelEvent};
use jait_term::engine::Cmd;
use jait_term::{KeyMods, WheelInput};

use crate::host::Ctx;
use crate::session::Session;

pub async fn handle(ctx: &Ctx, _session: &Session, id: RequestId, terminal_id: String, wheel: WheelEvent) -> Response {
    if ctx.roster.get(&terminal_id).is_none() {
        return Response::err(id, ErrorCode::NotFound, "no such Terminal");
    }
    let input = to_input(&wheel);
    match ctx.live.with_running(&terminal_id, |run| run.engine.send(Cmd::Wheel(input))) {
        Some(()) => Response::ok(id, &Done {}),
        None => Response::err(id, ErrorCode::Refused, "Terminal is stopped"),
    }
}

fn to_input(w: &WheelEvent) -> WheelInput {
    let m = w.mods;
    WheelInput { rows: w.rows, col: w.col, row: w.row, mods: KeyMods { shift: m.shift, alt: m.alt, ctrl: m.ctrl, logo: m.logo } }
}
