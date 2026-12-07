//! `reorder` and `move_to_tab`: arrange Terminals (local socket only). The
//! store changes first; the roster then gets one delta carrying the entries
//! whose Tab or `position` changed. Nothing here touches the Terminal's
//! shell, so a moved Terminal keeps running, and its start label (a store
//! column these calls never write) is unchanged.

use jait_proto::control::{ClientKind, Done, ErrorCode, RequestId, Response};

use crate::host::Ctx;
use crate::session::Session;
use crate::store::{tabs, terminals};

fn refuse_device(session: &Session, id: RequestId) -> Option<Response> {
    (session.client != ClientKind::Desktop)
        .then(|| Response::err(id, ErrorCode::LocalOnly, "Terminals can only be arranged from this Mac"))
}

/// Re-read the stored order and push what differs to the roster.
fn publish(ctx: &Ctx, records: Vec<terminals::TerminalRecord>) {
    let places: Vec<_> = records.into_iter().map(|r| (r.id, r.tab_id, r.position.max(0) as u32)).collect();
    ctx.roster.reposition(&places);
}

pub async fn reorder(ctx: &Ctx, session: &Session, id: RequestId, terminal_id: String, index: u32) -> Response {
    if let Some(r) = refuse_device(session, id) {
        return r;
    }
    let records = {
        let db = ctx.db.lock().unwrap_or_else(|p| p.into_inner());
        match terminals::reorder(&db, &terminal_id, index as usize).and_then(|found| {
            if found { terminals::list(&db).map(Some) } else { Ok(None) }
        }) {
            Ok(Some(records)) => records,
            Ok(None) => return Response::err(id, ErrorCode::NotFound, "no such Terminal"),
            Err(e) => return Response::err(id, ErrorCode::Internal, e.to_string()),
        }
    };
    publish(ctx, records);
    Response::ok(id, &Done {})
}

pub async fn move_to_tab(ctx: &Ctx, session: &Session, id: RequestId, terminal_id: String, tab_id: String) -> Response {
    if let Some(r) = refuse_device(session, id) {
        return r;
    }
    let records = {
        let db = ctx.db.lock().unwrap_or_else(|p| p.into_inner());
        let result: Result<_, (ErrorCode, String)> = (|| {
            let internal = |e: &dyn std::fmt::Display| (ErrorCode::Internal, e.to_string());
            if tabs::get(&db, &tab_id).map_err(|e| internal(&e))?.is_none() {
                return Err((ErrorCode::NotFound, "no such Tab".to_string()));
            }
            if !terminals::move_to_tab(&db, &terminal_id, &tab_id).map_err(|e| internal(&e))? {
                return Err((ErrorCode::NotFound, "no such Terminal".to_string()));
            }
            terminals::list(&db).map_err(|e| internal(&e))
        })();
        match result {
            Ok(records) => records,
            Err((code, why)) => return Response::err(id, code, why),
        }
    };
    publish(ctx, records);
    Response::ok(id, &Done {})
}
