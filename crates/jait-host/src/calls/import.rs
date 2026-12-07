//! `import`: the one-time hand-over of the app's Terminal records (JRST-768,
//! ADR 0007). Local socket only, and only while the Host holds no records.
//! The Host never reads `jait.db`; the app sends the records in its order.

use std::collections::HashSet;

use jait_proto::control::{ClientKind, ErrorCode, ImportResult, ImportTerminal, RequestId, Response};

use crate::host::Ctx;
use crate::roster::stopped_entry;
use crate::session::Session;
use crate::store::terminals::{self, Change, NewTerminal};

/// The start label: team, then project, as `team/project` (opaque to the Host).
fn start_label(t: &ImportTerminal) -> Option<String> {
    match (&t.team_id, &t.project_id) {
        (None, None) => None,
        (Some(team), None) => Some(team.clone()),
        (None, Some(project)) => Some(format!("/{project}")),
        (Some(team), Some(project)) => Some(format!("{team}/{project}")),
    }
}

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId, records: Vec<ImportTerminal>) -> Response {
    if session.client != ClientKind::Desktop {
        return Response::err(id, ErrorCode::LocalOnly, "import can only be done on this Mac");
    }
    let mut seen = HashSet::new();
    if !records.iter().all(|r| seen.insert(r.key.as_str())) {
        return Response::err(id, ErrorCode::Invalid, "duplicate keys in import");
    }
    let changes: Vec<Change> = records
        .into_iter()
        .map(|r| {
            let label = start_label(&r);
            Change::Insert(NewTerminal {
                id: r.key,
                name: r.name,
                tab_id: r.tab_id,
                cwd: r.cwd,
                start_label: label,
            })
        })
        .collect();

    // Check and write under one lock, so two imports cannot both see "empty".
    let stored = {
        let db = ctx.db.lock().unwrap();
        let empty = terminals::list(&db).map(|l| l.is_empty());
        match empty {
            Err(e) => return Response::err(id, ErrorCode::Internal, e.to_string()),
            Ok(false) => {
                return Response::err(id, ErrorCode::Refused, "the Host already holds Terminal records")
            }
            Ok(true) => {}
        }
        if let Err(e) = terminals::apply(&db, &changes) {
            return Response::err(id, ErrorCode::Internal, e.to_string());
        }
        match terminals::list(&db) {
            Ok(l) => l,
            Err(e) => return Response::err(id, ErrorCode::Internal, e.to_string()),
        }
    };

    ctx.roster.change(|b| {
        for r in &stored {
            b.upsert(stopped_entry(r));
        }
    });
    Response::ok(id, &ImportResult { imported: stored.len() })
}
