//! `begin_pairing`: mint the one-time token for the "Pair a phone" QR (ADR 0010).
//! Local socket only: a Device client is refused. A new call voids the old token.

use jait_proto::control::{BeginPairingResult, ClientKind, ErrorCode, RequestId, Response};

use crate::host::Ctx;
use crate::locked;
use crate::pairing::TOKEN_TTL_SECS;
use crate::session::Session;
use crate::store::rails;

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId) -> Response {
    if session.client != ClientKind::Desktop {
        return Response::err(id, ErrorCode::LocalOnly, "pairing can only be started on this Mac");
    }
    let token = ctx.pairing.begin();
    let host_id = {
        let db = locked(&ctx.db);
        rails::get(&db).ok().flatten().map(|r| r.host_id)
    };
    // The address lookup runs the Tailscale CLI; keep it off the async threads.
    let address = tokio::task::block_in_place(|| ctx.pairing.address());
    Response::ok(
        id,
        &BeginPairingResult {
            address,
            host_id,
            token: token.token,
            expires_at: token.expires_at,
            ttl_secs: TOKEN_TTL_SECS,
        },
    )
}
