//! `set_theme`: the desktop's terminal colours (JRST-871), so programs in Host
//! Terminals see its light or dark. Local-only (see `calls::is_local_only`).

use jait_proto::control::{Done, ErrorCode, RequestId, Response, ThemeInfo};
use jait_term::TermTheme;

use crate::host::Ctx;
use crate::session::Session;

fn to_theme(t: ThemeInfo) -> Option<TermTheme> {
    let ansi: [[u8; 3]; 16] = t.ansi.try_into().ok()?;
    Some(TermTheme { fg: t.fg, bg: t.bg, cursor: t.cursor, selection: t.selection, light: t.light, ansi })
}

pub async fn handle(ctx: &Ctx, _session: &Session, id: RequestId, theme: ThemeInfo) -> Response {
    let Some(theme) = to_theme(theme) else {
        return Response::err(id, ErrorCode::Invalid, "a theme needs 16 ANSI colours");
    };
    ctx.live.set_theme(theme);
    Response::ok(id, &Done {})
}
