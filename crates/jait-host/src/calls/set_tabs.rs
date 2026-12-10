//! `set_tabs`: the desktop replaces the Tab list (local socket only). The list
//! is stored, then pushed to every client as one `Event::Tabs`. `list_tabs`
//! lets a client fetch it on connect.

use jait_proto::control::{
    ClientKind, ErrorCode, Event, RequestId, Response, SetTabsResult, TabInfo, TabsResult,
};

use crate::host::Ctx;
use crate::session::Session;
use crate::store::tabs::{self, Tab};

fn to_info(t: Tab) -> TabInfo {
    TabInfo { id: t.id, name: t.name, team: t.team, project: t.project, cwd: t.cwd }
}

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId, infos: Vec<TabInfo>) -> Response {
    if session.client != ClientKind::Desktop {
        return Response::err(id, ErrorCode::LocalOnly, "Tabs can only be set from this Mac");
    }
    let rows: Vec<Tab> = infos
        .into_iter()
        .map(|t| Tab { id: t.id, name: t.name, team: t.team, project: t.project, cwd: t.cwd })
        .collect();
    let changed = {
        let db = ctx.db.lock().unwrap_or_else(|p| p.into_inner());
        let before = tabs::list(&db).ok();
        if let Err(e) = tabs::replace_all(&db, &rows) {
            return Response::err(id, ErrorCode::Internal, e.to_string());
        }
        before.map_or(true, |b| b != rows)
    };
    let count = rows.len();
    // Only a real change reaches clients.
    if changed {
        ctx.broadcast(Event::Tabs { tabs: rows.into_iter().map(to_info).collect() });
    }
    Response::ok(id, &SetTabsResult { count })
}

pub async fn list(ctx: &Ctx, id: RequestId) -> Response {
    let db = ctx.db.lock().unwrap_or_else(|p| p.into_inner());
    match tabs::list(&db) {
        Ok(t) => Response::ok(id, &TabsResult { tabs: t.into_iter().map(to_info).collect() }),
        Err(e) => Response::err(id, ErrorCode::Internal, e.to_string()),
    }
}
