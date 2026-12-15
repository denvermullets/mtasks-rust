//! Control-call dispatch: one `match` arm per [`Call`] variant.
//!
//! To add a call (jait-proto `control`: variant on `Call`, result struct):
//! 1. create `src/calls/<name>.rs` with
//!    `pub async fn handle(ctx: &Ctx, session: &Session, id: RequestId, <fields>) -> Response`
//!    (build it with `Response::ok(id, &result)` or `Response::err(id, ErrorCode::.., msg)`);
//! 2. add `mod <name>;` below and one arm in [`dispatch`];
//! 3. test it through `crate::testing` (see `tests/hello.rs` for the pattern).
//!
//! Handlers run inline on the connection task, in request order per connection.

use jait_proto::control::{Call, ClientKind, ErrorCode, Request, Response};
use jait_proto::envelope::Size;

mod approve_pairing;
mod attach;
mod begin_pairing;
mod end_pairing;
mod arrange;
mod blur;
mod close;
mod create;
mod detach;
mod foreground_pid;
mod focus;
mod import;
mod key;
mod list_devices;
mod mouse;
mod wheel;
mod paste;
mod retarget;
mod open_tab;
mod rails;
mod set_tabs;
mod set_theme;
mod rename;
mod report_size;
mod restart_to_update;
mod stop;
mod stop_all;
mod tailnet;
mod unpair;
mod remove_device;

use crate::host::Ctx;
use crate::session::Session;

/// Calls that exist only on the local socket (ADR 0011): a device-kind client
/// is refused with `LocalOnly`. THE one list: later tickets (pairing management,
/// Rails registration, restart-to-update) add their `Call` variant here.
pub fn is_local_only(call: &Call) -> bool {
    matches!(
        call,
        Call::SetTabs { .. }
            | Call::ForegroundPid { .. }
            | Call::Import { .. }
            | Call::Retarget { .. }
            | Call::Reorder { .. }
            | Call::MoveToTab { .. }
            | Call::StopAll
            | Call::Stop { .. }
            | Call::RestartToUpdate { .. }
            | Call::BeginPairing
            | Call::EndPairing
            | Call::ApprovePairing { .. }
            | Call::DenyPairing { .. }
            | Call::ListDevices
            | Call::RemoveDevice { .. }
            | Call::Tailnet
            | Call::SetTheme { .. }
            | Call::SetRails { .. }
            | Call::ClearRails {}
            | Call::Rails {}
            | Call::TabOpened { .. }
    )
}

/// Answer one request. Every request gets exactly one response with its id.
pub async fn dispatch(ctx: &Ctx, session: &Session, req: Request) -> Response {
    if session.client == ClientKind::Device && is_local_only(&req.call) {
        return Response::err(req.id, ErrorCode::LocalOnly, "not allowed from a device");
    }
    match req.call {
        Call::Attach { terminal_id } => attach::handle(ctx, session, req.id, terminal_id).await,
        Call::Restart { terminal_id } => attach::restart(ctx, session, req.id, terminal_id).await,
        Call::Resume { terminal_id, last_seq } => {
            attach::resume(ctx, session, req.id, terminal_id, last_seq).await
        }
        Call::Tailnet => tailnet::handle(ctx, session, req.id).await,
        Call::Detach { terminal_id } => detach::handle(ctx, session, req.id, terminal_id).await,
        Call::SetTheme { theme } => set_theme::handle(ctx, session, req.id, theme).await,
        Call::SetRails { host_id, token, base_url } => rails::set(ctx, session, req.id, host_id, token, base_url).await,
        Call::ClearRails {} => rails::clear(ctx, session, req.id).await,
        Call::Rails {} => rails::get(ctx, session, req.id).await,
        Call::Blur {} => blur::handle(ctx, session, req.id).await,
        Call::Focus { terminal_id } => focus::handle(ctx, session, req.id, terminal_id).await,
        Call::Key { terminal_id, key } => key::handle(ctx, session, req.id, terminal_id, key).await,
        Call::Paste { terminal_id, text } => paste::handle(ctx, session, req.id, terminal_id, text).await,
        Call::Mouse { terminal_id, mouse } => mouse::handle(ctx, session, req.id, terminal_id, mouse).await,
        Call::Wheel { terminal_id, wheel } => wheel::handle(ctx, session, req.id, terminal_id, wheel).await,
        Call::ReportSize { terminal_id, cols, rows, cell_w, cell_h } => {
            report_size::handle(ctx, session, req.id, terminal_id, Size { cols, rows, cell_w, cell_h }).await
        }
        Call::BeginPairing => begin_pairing::handle(ctx, session, req.id).await,
        Call::ApprovePairing { pairing_id } => approve_pairing::handle(ctx, session, req.id, pairing_id, true).await,
        Call::DenyPairing { pairing_id } => approve_pairing::handle(ctx, session, req.id, pairing_id, false).await,
        Call::EndPairing => end_pairing::handle(ctx, session, req.id).await,
        Call::RemoveDevice { device_id } => remove_device::handle(ctx, req.id, device_id).await,
        Call::Unpair {} => unpair::handle(ctx, session, req.id).await,
        Call::ListDevices => list_devices::handle(ctx, req.id).await,
        Call::Create { tab_id, name, cwd, team_id, project_id } => {
            create::handle(ctx, session, req.id, create::Fields { tab_id, name, cwd, team_id, project_id }).await
        }
        Call::Close { terminal_id, confirm } => close::handle(ctx, session, req.id, terminal_id, confirm).await,
        Call::Rename { terminal_id, name } => rename::handle(ctx, session, req.id, terminal_id, name).await,
        Call::Reorder { terminal_id, index } => arrange::reorder(ctx, session, req.id, terminal_id, index).await,
        Call::MoveToTab { terminal_id, tab_id } => arrange::move_to_tab(ctx, session, req.id, terminal_id, tab_id).await,
        Call::Import { terminals } => import::handle(ctx, session, req.id, terminals).await,
        Call::Retarget { start, old_cwd, new_cwd } => {
            retarget::handle(ctx, session, req.id, start, old_cwd, new_cwd).await
        }
        Call::SetTabs { tabs } => set_tabs::handle(ctx, session, req.id, tabs).await,
        Call::ListTabs => set_tabs::list(ctx, req.id).await,
        Call::OpenTab { team_key, project_remote_id } => {
            open_tab::handle(ctx, session, req.id, team_key, project_remote_id).await
        }
        Call::TabOpened { request_id, tab_id, error } => {
            open_tab::answered(ctx, req.id, request_id, tab_id, error).await
        }
        Call::Stop { terminal_id, confirm } => stop::handle(ctx, session, req.id, terminal_id, confirm).await,
        Call::StopAll => stop_all::handle(ctx, session, req.id).await,
        Call::RestartToUpdate { confirm } => restart_to_update::handle(ctx, session, req.id, confirm).await,
        Call::ForegroundPid { terminal_ids } => foreground_pid::handle(ctx, session, req.id, terminal_ids).await,
        Call::List => Response::ok(req.id, &ctx.roster.snapshot()),
        // `Unknown` never reaches dispatch (decode ignores it).
        _ => Response::err(req.id, ErrorCode::Invalid, "unsupported call"),
    }
}

/// The start label: `team/project`, `team`, or `/project`; None with neither.
/// Opaque to the Host (JRST-813); every place that builds one uses this.
pub(crate) fn start_label(team: Option<&str>, project: Option<&str>) -> Option<String> {
    match (team, project) {
        (None, None) => None,
        (Some(team), None) => Some(team.to_string()),
        (None, Some(project)) => Some(format!("/{project}")),
        (Some(team), Some(project)) => Some(format!("{team}/{project}")),
    }
}
