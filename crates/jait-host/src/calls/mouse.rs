//! `mouse`: a pointer event from a client. Reported to the program only while
//! it tracks the mouse, in the encoding it asked for (the emulator does the
//! encoding). Otherwise dropped: selection is the client's own business, so
//! the Host's emulator must not start one.
//!
//! Typing makes the sender the Input holder (JRST-800).

use jait_proto::control::{Done, ErrorCode, Mods, MouseAction, MouseButton, MouseEvent, RequestId, Response};
use jait_term::engine::Cmd;
use jait_term::{KeyMods, MouseAction as TermAction, MouseButton as TermButton, MouseInput};

use crate::host::Ctx;
use crate::session::Session;

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId, terminal_id: String, mouse: MouseEvent) -> Response {
    if ctx.roster.get(&terminal_id).is_none() {
        return Response::err(id, ErrorCode::NotFound, "no such Terminal");
    }
    let Some(input) = to_input(&mouse) else {
        return Response::err(id, ErrorCode::Invalid, "unknown mouse event");
    };
    // The sender is now the Input holder; the PTY follows its size (JRST-800).
    ctx.take_input(&terminal_id, session);
    // The check and the report happen together on the owner thread, so a
    // program that just turned tracking off never sees a stray report.
    let sent = ctx.live.with_running(&terminal_id, |run| {
        run.engine.send(Cmd::Inspect(Box::new(move |emu| {
            if emu.mouse_tracking() {
                emu.mouse(input);
            }
        })))
    });
    match sent {
        Some(()) => Response::ok(id, &Done {}),
        None => Response::err(id, ErrorCode::Refused, "Terminal is stopped"),
    }
}

fn to_button(b: MouseButton) -> Option<TermButton> {
    match b {
        MouseButton::Left => Some(TermButton::Left),
        MouseButton::Middle => Some(TermButton::Middle),
        MouseButton::Right => Some(TermButton::Right),
        MouseButton::Unknown => None,
    }
}

fn to_input(m: &MouseEvent) -> Option<MouseInput> {
    let action = match m.action {
        MouseAction::Press(b) => TermAction::Press(to_button(b)?),
        MouseAction::Release(b) => TermAction::Release(to_button(b)?),
        MouseAction::Move => TermAction::Move,
        MouseAction::Unknown => return None,
    };
    let Mods { shift, alt, ctrl, logo } = m.mods;
    Some(MouseInput { action, col: m.col, row: m.row, mods: KeyMods { shift, alt, ctrl, logo } })
}
