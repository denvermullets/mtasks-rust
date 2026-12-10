//! `list_devices`: the Paired devices for the desktop's Settings (ADR 0010).
//! Local socket only (see `is_local_only`). Never returns a secret hash.

use jait_proto::control::{DeviceInfo, DevicesResult, ErrorCode, RequestId, Response};

use crate::host::Ctx;
use crate::store::devices;

pub async fn handle(ctx: &Ctx, id: RequestId) -> Response {
    let db = ctx.db.lock().unwrap_or_else(|p| p.into_inner());
    match devices::list(&db) {
        Ok(list) => Response::ok(
            id,
            &DevicesResult {
                devices: list
                    .into_iter()
                    .map(|d| DeviceInfo {
                        id: d.id,
                        name: d.name,
                        login: d.login,
                        paired_at: d.paired_at,
                        last_seen: d.last_seen,
                    })
                    .collect(),
            },
        ),
        Err(e) => Response::err(id, ErrorCode::Internal, e.to_string()),
    }
}
