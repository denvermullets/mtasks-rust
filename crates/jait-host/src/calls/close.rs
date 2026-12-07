//! `close`: end a Terminal's shell and remove its record. A Busy Terminal
//! needs `confirm`; without it nothing changes and the client asks the person.
//! The roster delta goes out after the Terminal's last stream bytes (the
//! shell is ended and drained first once JRST-795 owns the PTY).

use jait_proto::control::{Done, ErrorCode, RequestId, Response};

use crate::host::Ctx;
use crate::session::Session;
use crate::store::{runs, terminals};

pub async fn handle(ctx: &Ctx, _session: &Session, id: RequestId, terminal_id: String, confirm: bool) -> Response {
    if ctx.roster.get(&terminal_id).is_none() {
        return Response::err(id, ErrorCode::NotFound, "no such Terminal");
    }
    if !confirm && ctx.is_busy(&terminal_id) {
        return Response::err(id, ErrorCode::NeedsConfirm, "busy");
    }
    // JRST-795: end the shell and flush its remaining stream bytes here,
    // before the record goes and the delta is pushed.
    {
        let db = ctx.db.lock().unwrap_or_else(|p| p.into_inner());
        let stored = runs::mark_stopped(&db, &[&terminal_id])
            .and_then(|()| terminals::delete(&db, &terminal_id));
        if let Err(e) = stored {
            return Response::err(id, ErrorCode::Internal, e.to_string());
        }
    }
    ctx.roster.remove(&terminal_id);
    Response::ok(id, &Done {})
}
