//! `retarget`: the desktop's folder following (local socket only). Every
//! record whose start label is `start` and whose working directory is
//! `old_cwd` gets `new_cwd`, whichever Tab it is in. The label is matched as an
//! opaque string. Open shells do not move; the next start uses the new folder.

use jait_proto::control::{ClientKind, ErrorCode, RequestId, Response, RetargetResult};

use crate::host::Ctx;
use crate::session::Session;
use crate::store::terminals::{self, Change};

pub async fn handle(
    ctx: &Ctx,
    session: &Session,
    id: RequestId,
    start: Option<String>,
    old_cwd: Option<String>,
    new_cwd: Option<String>,
) -> Response {
    if session.client != ClientKind::Desktop {
        return Response::err(id, ErrorCode::LocalOnly, "Folders can only be retargeted from this Mac");
    }
    let updated = {
        let db = ctx.db.lock().unwrap_or_else(|p| p.into_inner());
        let records = match terminals::list(&db) {
            Ok(r) => r,
            Err(e) => return Response::err(id, ErrorCode::Internal, e.to_string()),
        };
        let changes: Vec<Change> = records
            .into_iter()
            .filter(|r| r.start_label == start && r.cwd == old_cwd)
            .map(|r| Change::SetCwd { id: r.id, cwd: new_cwd.clone() })
            .collect();
        if old_cwd != new_cwd && !changes.is_empty() {
            if let Err(e) = terminals::apply(&db, &changes) {
                return Response::err(id, ErrorCode::Internal, e.to_string());
            }
            changes.len()
        } else {
            0
        }
    };
    Response::ok(id, &RetargetResult { updated })
}
