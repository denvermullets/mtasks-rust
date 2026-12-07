//! `attach`: "I'm showing this Terminal, stream it" (ADR 0011). Starts a Stopped
//! Terminal in its record's working directory, then the client gets a snapshot
//! and every Output frame after it (see `crate::live`).

use jait_proto::hello::SnapshotFormat;
use jait_proto::control::{AttachResult, ErrorCode, RequestId, Response};

use crate::host::Ctx;
use crate::live::AttachError;
use crate::session::Session;

/// `resume`: attach an Open Terminal from `last_seq` (replay if the ring has it,
/// else a snapshot). A Terminal that is not Open is NotFound.
pub async fn resume(
    ctx: &Ctx,
    session: &Session,
    id: RequestId,
    terminal_id: String,
    last_seq: u64,
) -> Response {
    match ctx.resume(session, &terminal_id, last_seq).await {
        Ok((seq, replayed)) => {
            let reemit = !replayed && session.snapshot_format == SnapshotFormat::VtReemit;
            Response::ok(id, &jait_proto::control::ResumeResult { seq, replayed, reemit })
        }
        Err(AttachError::NotFound) => Response::err(id, ErrorCode::NotFound, "no such open Terminal"),
        Err(AttachError::Internal(m)) => Response::err(id, ErrorCode::Internal, m),
    }
}

pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId, terminal_id: String) -> Response {
    answer(ctx, session, id, terminal_id, false).await
}

/// `restart`: like `attach`, but starts a Terminal whose shell exited by itself.
pub async fn restart(ctx: &Ctx, session: &Session, id: RequestId, terminal_id: String) -> Response {
    answer(ctx, session, id, terminal_id, true).await
}

async fn answer(ctx: &Ctx, session: &Session, id: RequestId, terminal_id: String, restart: bool) -> Response {
    match ctx.attach_as(session, &terminal_id, restart).await {
        Ok(seq) => {
            let reemit = session.snapshot_format == SnapshotFormat::VtReemit;
            Response::ok(id, &AttachResult { seq, reemit })
        }
        Err(AttachError::NotFound) => Response::err(id, ErrorCode::NotFound, "no such Terminal"),
        Err(AttachError::Internal(m)) => Response::err(id, ErrorCode::Internal, m),
    }
}
