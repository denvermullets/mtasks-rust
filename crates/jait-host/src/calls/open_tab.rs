//! `open_tab`: a client asks for a new desktop Tab on a team (and project).
//! The Host can't make one (only the desktop does, ADR 0007): it relays the
//! request to the desktop as `Event::OpenTab` and waits for `tab_opened`.
//! The desktop sends `set_tabs` first, so the Tab is stored by the time the
//! answer comes back and a `create` into it works at once.

use jait_proto::control::{Done, ErrorCode, Event, OpenTabResult, RequestId, Response};

use crate::host::Ctx;
use crate::session::Session;

/// Why a request fails when there is no desktop app to open the Tab.
pub const NO_DESKTOP: &str = "Open JAIT on this Mac to start a new Tab";

pub async fn handle(
    ctx: &Ctx,
    _session: &Session,
    id: RequestId,
    team_key: String,
    project_remote_id: Option<i64>,
) -> Response {
    if team_key.trim().is_empty() {
        return Response::err(id, ErrorCode::Invalid, "no team");
    }
    if !ctx.tab_requests.desktop_present() {
        return Response::err(id, ErrorCode::Refused, NO_DESKTOP);
    }
    let (request_id, answer) = ctx.tab_requests.open();
    ctx.broadcast(Event::OpenTab { request_id: request_id.clone(), team_key, project_remote_id });
    match tokio::time::timeout(ctx.tab_requests.answer_within(), answer).await {
        Ok(Ok(Ok(tab_id))) => Response::ok(id, &OpenTabResult { tab_id }),
        Ok(Ok(Err(why))) => Response::err(id, ErrorCode::Refused, why),
        // Dropped without an answer, or too slow: the desktop isn't listening.
        Ok(Err(_)) | Err(_) => {
            ctx.tab_requests.forget(&request_id);
            Response::err(id, ErrorCode::Refused, "JAIT on this Mac didn't open the Tab")
        }
    }
}

/// The desktop's answer to an `Event::OpenTab` (local socket only).
pub async fn answered(
    ctx: &Ctx,
    id: RequestId,
    request_id: String,
    tab_id: Option<String>,
    error: Option<String>,
) -> Response {
    let answer = match (tab_id, error) {
        (Some(tab), _) => Ok(tab),
        (None, Some(why)) => Err(why),
        (None, None) => Err("JAIT on this Mac couldn't open the Tab".to_string()),
    };
    if ctx.tab_requests.answer(&request_id, answer) {
        Response::ok(id, &Done {})
    } else {
        Response::err(id, ErrorCode::NotFound, "no such request")
    }
}
