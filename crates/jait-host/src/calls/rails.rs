//! `set_rails` / `clear_rails` / `rails`: the Host's Rails registration (ADR
//! 0012). The desktop registers the Host with Rails and hands the result over
//! here; the reporter (`crate::rails_report`) picks it up at once. Local-only
//! (see `calls::is_local_only`). The token never leaves in an answer.

use jait_proto::control::{Done, ErrorCode, RailsResult, RequestId, Response};

use crate::host::Ctx;
use crate::session::Session;
use crate::store::rails::{self, Registration};

pub async fn set(ctx: &Ctx, _session: &Session, id: RequestId, host_id: String, token: String, base_url: String) -> Response {
    let (host_id, token, base_url) = (host_id.trim(), token.trim(), base_url.trim().trim_end_matches('/'));
    if host_id.is_empty() || token.is_empty() || base_url.is_empty() {
        return Response::err(id, ErrorCode::Invalid, "host_id, token and base_url are required");
    }
    let reg = Registration { host_id: host_id.into(), token: token.into(), base_url: base_url.into() };
    if rails::set(&crate::locked(&ctx.db), &reg).is_err() {
        return Response::err(id, ErrorCode::Internal, "could not store the registration");
    }
    ctx.rails_changed();
    Response::ok(id, &Done {})
}

pub async fn clear(ctx: &Ctx, _session: &Session, id: RequestId) -> Response {
    let _ = rails::clear(&crate::locked(&ctx.db));
    ctx.rails_changed();
    Response::ok(id, &Done {})
}

pub async fn get(ctx: &Ctx, _session: &Session, id: RequestId) -> Response {
    let reg = rails::get(&crate::locked(&ctx.db)).ok().flatten().map(|r| r.public());
    let result = RailsResult {
        host_id: reg.as_ref().map(|r| r.host_id.clone()),
        base_url: reg.map(|r| r.base_url),
    };
    Response::ok(id, &result)
}
