//! `rename`: set a Terminal's name. The name is the user's, never the
//! program's title. Stored, then one roster delta to every client.

use jait_proto::control::{Done, ErrorCode, RequestId, Response};

use crate::host::Ctx;
use crate::session::Session;
use crate::store::terminals;

pub async fn handle(ctx: &Ctx, _session: &Session, id: RequestId, terminal_id: String, name: String) -> Response {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Response::err(id, ErrorCode::Invalid, "name is empty");
    }
    if ctx.roster.get(&terminal_id).is_none() {
        return Response::err(id, ErrorCode::NotFound, "no such Terminal");
    }
    {
        let db = ctx.db.lock().unwrap_or_else(|p| p.into_inner());
        if let Err(e) = terminals::rename(&db, &terminal_id, &name) {
            return Response::err(id, ErrorCode::Internal, e.to_string());
        }
    }
    ctx.roster.update(&terminal_id, |e| e.name = name);
    Response::ok(id, &Done {})
}
