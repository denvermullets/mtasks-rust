//! `create`: add a Terminal at the end of a Tab. It starts Stopped (no PTY
//! yet); its shell starts on first attach (JRST-795). The record is stored,
//! then one roster delta goes to every client.

use jait_proto::control::{CreateResult, ErrorCode, RequestId, Response};

use crate::host::Ctx;
use crate::roster::stopped_entry;
use crate::session::Session;
use crate::store::tabs;
use crate::store::terminals::{self, NewTerminal};

/// The fields of a `create` request.
pub struct Fields {
    pub tab_id: String,
    pub name: String,
    pub cwd: Option<String>,
    pub team_id: Option<String>,
    pub project_id: Option<String>,
}

pub async fn handle(ctx: &Ctx, _session: &Session, id: RequestId, f: Fields) -> Response {
    let terminal_id = uuid::Uuid::new_v4().to_string();
    let record = {
        let db = ctx.db.lock().unwrap_or_else(|p| p.into_inner());
        let tab = match tabs::get(&db, &f.tab_id) {
            Err(e) => return Response::err(id, ErrorCode::Internal, e.to_string()),
            Ok(None) => return Response::err(id, ErrorCode::NotFound, "no such Tab"),
            Ok(Some(tab)) => tab,
        };
        // No start label of its own: inherit the Tab's (ADR 0007).
        let start_label = if f.team_id.is_some() || f.project_id.is_some() {
            super::start_label(f.team_id.as_deref(), f.project_id.as_deref())
        } else {
            super::start_label(tab.team.as_deref(), tab.project.as_deref())
        };
        let new = NewTerminal {
            id: terminal_id.clone(),
            name: f.name,
            tab_id: f.tab_id,
            // No folder given (the phone never gives one): the Tab's (ADR 0023).
            cwd: f.cwd.or(tab.cwd),
            start_label,
        };
        if let Err(e) = terminals::insert(&db, &new) {
            return Response::err(id, ErrorCode::Internal, e.to_string());
        }
        match terminals::get(&db, &terminal_id) {
            Ok(Some(r)) => r,
            Ok(None) => return Response::err(id, ErrorCode::Internal, "record vanished"),
            Err(e) => return Response::err(id, ErrorCode::Internal, e.to_string()),
        }
    };
    ctx.roster.upsert(stopped_entry(&record));
    Response::ok(id, &CreateResult { terminal_id })
}
