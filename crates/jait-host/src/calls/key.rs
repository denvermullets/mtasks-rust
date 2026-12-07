//! `key`: a logical key press, encoded here with the Terminal's current
//! emulator modes (ADR 0007) and written to the PTY.
//!
//! Typing makes the sender the Input holder (JRST-800).

use jait_proto::control::{Done, ErrorCode, Key, KeyEvent, RequestId, Response};
use jait_term::engine::Cmd;
use jait_term::{KeyInput, KeyMods, TermKey};

use crate::host::Ctx;
use crate::session::Session;

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId, terminal_id: String, key: KeyEvent) -> Response {
    if ctx.roster.get(&terminal_id).is_none() {
        return Response::err(id, ErrorCode::NotFound, "no such Terminal");
    }
    let Some(input) = to_input(&key) else {
        return Response::err(id, ErrorCode::Invalid, "unknown key");
    };
    // The sender is now the Input holder; the PTY follows its size (JRST-800).
    ctx.take_input(&terminal_id, session);
    // The engine's owner thread encodes it against the modes as of that moment.
    let sent = ctx.live.with_running(&terminal_id, |run| run.engine.send(Cmd::Key(input)));
    match sent {
        Some(()) => Response::ok(id, &Done {}),
        None => Response::err(id, ErrorCode::Refused, "Terminal is stopped"),
    }
}

fn to_input(k: &KeyEvent) -> Option<KeyInput> {
    let key = match k.key {
        Key::Char(c) => TermKey::Char(c),
        Key::Space => TermKey::Space,
        Key::Enter => TermKey::Enter,
        Key::Escape => TermKey::Escape,
        Key::Backspace => TermKey::Backspace,
        Key::Tab => TermKey::Tab,
        Key::Delete => TermKey::Delete,
        Key::Insert => TermKey::Insert,
        Key::Home => TermKey::Home,
        Key::End => TermKey::End,
        Key::PageUp => TermKey::PageUp,
        Key::PageDown => TermKey::PageDown,
        Key::ArrowUp => TermKey::ArrowUp,
        Key::ArrowDown => TermKey::ArrowDown,
        Key::ArrowLeft => TermKey::ArrowLeft,
        Key::ArrowRight => TermKey::ArrowRight,
        Key::F(n) if (1..=12).contains(&n) => TermKey::F(n),
        Key::F(_) | Key::Unknown => return None,
    };
    Some(KeyInput {
        key,
        mods: KeyMods { shift: k.mods.shift, alt: k.mods.alt, ctrl: k.mods.ctrl, logo: k.mods.logo },
        text: k.text.clone(),
        option_as_alt: k.option_as_alt,
    })
}
