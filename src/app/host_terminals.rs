//! JRST-826: New, Close and Rename Terminals through the Host. The routing
//! decisions are in `host_client::terminals`; this is the app wiring: send the
//! calls, turn their answers into strip changes, and keep the strip in step
//! with the Host's roster.

use std::collections::HashSet;

use jait_proto::control::Call;

use super::{App, Modal, ToastKind};
use crate::host_client::terminals::{self, Arrange, CloseAnswer, LocalRecord};
use crate::host_client::{background, update, Answer, Pending};
use crate::terminal::{HostOp, Scope, TerminalId, TerminalMessage};

/// What a tracked Terminal call was for, kept until its answer arrives.
#[derive(Debug, Clone)]
pub(super) enum HostCall {
    /// A New Terminal: where it goes once the roster delta puts it in the strip.
    Create { scope: Scope, slot: usize },
    /// A Close of the Terminal with this record key.
    Close { key: String },
    /// JRST-827: a move or reorder of the Terminal with this key.
    Arrange { key: String },
}

impl App {
    /// New / NewIn through the Host (JRST-839: the only path). While the link
    /// is not up with its roster loaded, the ask waits as `pending_new` (at
    /// most one; the newest wins) and is replayed when the roster loads.
    pub(super) fn host_new_terminal(&mut self, m: TerminalMessage) {
        let Some(scope) = self.panel_scope() else { return };
        if !(self.host.is_up() && self.host.roster().is_loaded()) {
            self.pending_new = Some(m);
            return;
        }
        self.terminals.set_team_labels(self.teams.iter().map(|t| (t.id.clone(), t.identifier.clone())).collect());
        let Some((call, slot)) = self.terminals.host_create(&m, &scope) else { return };
        match self.host.call_tracked(call, Pending::Create) {
            Some(id) => {
                self.host_calls.insert(id, HostCall::Create { scope, slot });
            }
            None => self.pending_new = Some(m),
        }
    }

    /// Replays the New that waited for the Host, once it is ready.
    pub(super) fn take_pending_new(&mut self) -> Option<TerminalMessage> {
        if self.host.is_up() && self.host.roster().is_loaded() {
            self.pending_new.take()
        } else {
            None
        }
    }

    /// JRST-870: the Tab's running Host Terminals (none while the link is down).
    fn host_stop_targets(&self, tab: crate::tabs::TabId) -> Vec<terminals::StopTarget> {
        if !self.host.is_up() {
            return Vec::new();
        }
        terminals::stop_targets(&self.terminals.record_names(), &tab.to_string(), self.host.roster().entries())
    }

    /// Names of the Terminals in a Tab with a program running, from the
    /// Host's roster (none while the link is down).
    pub(super) fn tab_busy_names(&self, tab: crate::tabs::TabId) -> Vec<String> {
        self.terminals.busy_names(tab)
    }

    /// JRST-870: the Tab is closing but may come back, so its Host Terminals
    /// stop and keep their records (Stopped; they start on first show). Sent
    /// untracked; the roster delta is the answer. Call before the strip
    /// forgets anything.
    pub(super) fn host_stop_tab(&mut self, tab: crate::tabs::TabId) {
        let targets = self.host_stop_targets(tab);
        if let Some(h) = self.host.handle() {
            for t in targets {
                h.call(terminals::stop_call(&t.key));
            }
        }
    }

    /// Close through the Host; `confirm` once the user agreed to stop a
    /// running program.
    pub(super) fn host_close(&mut self, id: TerminalId, confirm: bool) {
        let Some(key) = self.terminals.key_of(id) else { return };
        let call = Call::Close { terminal_id: key.clone(), confirm };
        match self.host.call_tracked(call, Pending::Close) {
            Some(req) => {
                self.host_calls.insert(req, HostCall::Close { key });
            }
            None => self.push_toast("Could not close the Terminal: the Host is not connected", ToastKind::Error, false),
        }
    }

    /// JRST-879: a shell that exits by itself (`exit`, Ctrl-D) closes its
    /// Terminal and Pane, with no Restart-or-Close notice. Nothing runs in it,
    /// so the Close is already confirmed. A key whose Close is still pending is
    /// not sent again on the next roster event.
    pub(super) fn close_exited_terminals(&mut self, exited: &HashSet<String>) {
        for key in exited {
            let closing = self.host_calls.values().any(|c| matches!(c, HostCall::Close { key: k } if k == key));
            if closing {
                continue;
            }
            if let Some(id) = self.terminals.id_of_key(key) {
                self.host_close(id, true);
            }
        }
    }

    /// Everything the Host side of Terminals does after a Host event or a
    /// strip change: answers to tracked calls, the strip's calls, and the
    /// roster reconcile.
    pub(super) fn host_terminals_step(&mut self, answers: &[Answer]) {
        for answer in answers {
            match answer.pending {
                Pending::Create => self.host_created(answer),
                Pending::Close => self.host_close_answered(answer),
                Pending::Arrange => self.host_arranged(answer),
                Pending::RestartToUpdate => self.host_restart_answered(answer),
                _ => {}
            }
        }
        if !self.host.is_up() {
            // Pending calls die with the link; nothing is left to wait for.
            self.host_calls.retain(|_, c| !matches!(c, HostCall::Arrange { .. }));
        }
        if self.host.is_up() && self.host.roster().is_loaded() {
            self.host_reconcile();
        }
    }

    /// The answer to Settings' Stop all Terminals (JRST-837).
    pub(super) fn host_stop_all_step(&mut self, answers: &[Answer]) {
        for answer in answers.iter().filter(|a| a.pending == Pending::StopAll) {
            match background::stopped(&answer.response) {
                Ok(0) => self.push_toast("No Terminals were open", ToastKind::Info, false),
                Ok(1) => self.push_toast("Stopped 1 Terminal", ToastKind::Info, false),
                Ok(n) => self.push_toast(format!("Stopped {n} Terminals"), ToastKind::Info, false),
                Err(why) => self.push_toast(format!("Could not stop Terminals: {why}"), ToastKind::Error, false),
            }
        }
    }

    /// The status-bar action: ask the Host to stop every Terminal and upgrade.
    /// Without `confirm` the Host answers NeedsConfirm when a program runs.
    pub(super) fn host_restart_to_update(&mut self, confirm: bool) {
        self.modal = Modal::None;
        if !self.host.update_waiting() {
            return;
        }
        self.host.call_tracked(Call::RestartToUpdate { confirm }, Pending::RestartToUpdate);
    }

    fn host_restart_answered(&mut self, answer: &Answer) {
        match update::answer(&answer.response) {
            // The Host execs the new binary; the link drops and reconnects by itself.
            update::Answer::Started => self.host.expect_stop(),
            update::Answer::NeedsConfirm => self.modal = Modal::HostRestartConfirm,
            update::Answer::Failed(why) => {
                self.push_toast(format!("Could not restart the Terminals: {why}"), ToastKind::Error, false)
            }
        }
    }

    fn host_created(&mut self, answer: &Answer) {
        let Some(HostCall::Create { scope, slot }) = self.host_calls.remove(&answer.response.id) else { return };
        match terminals::created(&answer.response) {
            Ok(key) => self.terminals.host_expect(key, scope, slot),
            Err(why) => self.push_toast(format!("Could not create a Terminal: {why}"), ToastKind::Error, false),
        }
    }

    /// The Host answered a move or reorder. A refusal needs no action: the
    /// roster (already reconciled or about to be) is the truth.
    fn host_arranged(&mut self, answer: &Answer) {
        self.host_calls.remove(&answer.response.id);
    }

    fn host_close_answered(&mut self, answer: &Answer) {
        let Some(HostCall::Close { key }) = self.host_calls.remove(&answer.response.id) else { return };
        match terminals::close_answer(&answer.response) {
            CloseAnswer::Closed => self.terminals.host_closed(&key),
            CloseAnswer::NeedsConfirm => {
                if let Some(id) = self.terminals.id_of_key(&key) {
                    self.modal = Modal::TerminalCloseConfirm(id);
                }
            }
            CloseAnswer::Failed(why) => self.push_toast(format!("Could not close the Terminal: {why}"), ToastKind::Error, false),
        }
    }

    /// Bring the strip in line with the Host's roster: Terminals made by
    /// another client appear in their Tab, closed ones go, renames follow,
    /// and a Terminal asked of the Host is placed in its Pane.
    fn host_reconcile(&mut self) {
        let names = self.terminals.record_names();
        let arranging: HashSet<&str> = self
            .host_calls
            .values()
            .filter_map(|c| match c {
                HostCall::Arrange { key } => Some(key.as_str()),
                _ => None,
            })
            .collect();
        let local: Vec<LocalRecord> = names
            .iter()
            .map(|(key, name, tab)| LocalRecord { key, name, tab, arranging: arranging.contains(key.as_str()) })
            .collect();
        let open_tabs: HashSet<String> = self
            .tab_set
            .as_ref()
            .map(|set| set.tabs().iter().map(|t| t.id.to_string()).collect())
            .unwrap_or_default();
        let roster = self.host.roster();
        let plan = terminals::plan(&local, roster.entries(), &self.host_seen, |t| open_tabs.contains(t));
        let adopt: Vec<(String, String, String)> = plan
            .adopt
            .iter()
            .filter_map(|e| Some((e.terminal_id.clone(), e.name.clone(), e.tab_id.clone()?)))
            .collect();
        // Records restored at launch are never adopted (the strip already has
        // them), so claim every one the Host has, or the list skips it.
        let claim: Vec<String> = roster.entries().iter().map(|e| e.terminal_id.clone()).collect();
        let (remove, rename, retab, order) = (plan.remove, plan.rename, plan.retab, plan.order);
        self.host_seen.extend(roster.entries().iter().map(|e| e.terminal_id.clone()));
        for (key, name, tab) in adopt {
            if let Some(tab) = crate::tabs::TabId::parse(&tab) {
                self.terminals.host_adopt(&key, &name, tab);
            }
        }
        for key in &claim {
            self.terminals.host_claim(key);
        }
        for key in remove {
            self.terminals.host_closed(&key);
        }
        for (key, name) in rename {
            self.terminals.host_renamed(&key, &name);
        }
        for (key, tab) in retab {
            if let Some(tab) = crate::tabs::TabId::parse(&tab) {
                self.terminals.host_retab(&key, tab);
            }
        }
        for (tab, keys) in order {
            if let Some(tab) = crate::tabs::TabId::parse(&tab) {
                self.terminals.host_order(tab, &keys);
            }
        }
        self.terminals.host_place_expected();
    }

    /// JRST-824: tell the Host each shown Host Terminal's Pane size and which
    /// one is focused, only what changed since the last message. Nothing
    /// while the link is down (the next connect starts from scratch).
    pub(super) fn send_host_report(&mut self) {
        if !self.host.is_up() {
            self.host_report.reset();
            return;
        }
        let roster = self.host.roster();
        let want = self.terminals.host_wants(|key| roster.get(key).is_some());
        let calls = self.host_report.next(&want);
        if let Some(handle) = self.host.handle() {
            for call in calls {
                handle.call(call);
            }
        }
    }

    /// JRST-871: tell the Host the app's terminal colours (once per
    /// connection, then when the theme changes), so programs in Host
    /// Terminals see its light or dark.
    pub(super) fn send_host_theme(&mut self) {
        let up = self.host.is_up();
        let key = crate::theme::tok().key;
        if let Some(call) = self.host_theme.next(up, key, crate::terminal::active_term_theme) {
            self.host.handle().map(|h| h.call(call));
        }
    }

    /// Send the strip's own changes (rename, forgotten Tab) to the Host.
    pub(super) fn send_host_ops(&mut self) {
        // Typing, paste and pointer input for Host Terminals (JRST-823): sent
        // as-is, in order, with no tracking (a failed call loses one event,
        // as a dropped key would). Nothing is sent while the link is down.
        for call in self.terminals.host_input() {
            if let Some(h) = self.host.handle() {
                h.call(call);
            }
        }
        let ops = self.terminals.take_outgoing();
        if ops.is_empty() {
            return;
        }
        let up = self.host.is_up();
        for op in ops {
            if let HostOp::Retarget { team, project, old, new } = op {
                // Folder following: the Host moves every record with this start
                // label and old folder. Nothing to do while it is not up.
                if up {
                    self.host.handle().map(|h| h.call(terminals::retarget_call(&team, project.as_deref(), old, new)));
                }
                continue;
            }
            if let HostOp::Restart { key } = op {
                // The Host starts it and streams the new screen to the fresh
                // mirror; say size and focus again for the new shell.
                if up {
                    self.host_report.forget(std::slice::from_ref(&key));
                    self.host.handle().map(|h| h.call(Call::Restart { terminal_id: key }));
                }
                continue;
            }
            let (key, call, tracked) = match op {
                HostOp::Rename { key, name } => (key.clone(), Call::Rename { terminal_id: key, name }, false),
                HostOp::Forget { key } => (key.clone(), Call::Close { terminal_id: key, confirm: true }, false),
                HostOp::MoveToTab { key, tab } => {
                    (key.clone(), terminals::arrange_call(&key, Arrange::MoveToTab(tab)), true)
                }
                #[cfg(test)]
                HostOp::Reorder { key, index } => {
                    (key.clone(), terminals::arrange_call(&key, Arrange::Reorder(index)), true)
                }
                HostOp::Retarget { .. } | HostOp::Restart { .. } => continue,
            };
            let known = self.host.roster().get(&key).is_some();
            if !(up && known) {
                continue;
            }
            if tracked {
                if let Some(req) = self.host.call_tracked(call, Pending::Arrange) {
                    self.host_calls.insert(req, HostCall::Arrange { key });
                }
            } else {
                self.host.handle().map(|h| h.call(call));
            }
        }
    }
}

impl App {
    /// JRST-856: asks the Host for the Paired devices when the list is stale
    /// (link came up or the Host said it changed), and takes the answer into
    /// Settings. No timer; one question at a time.
    pub(super) fn host_devices_step(&mut self, answers: &[Answer]) {
        if self.host.take_devices_changed() {
            self.host_devices.mark_stale();
        }
        let mut changed = false;
        for a in answers.iter().filter(|a| a.pending == Pending::Devices) {
            changed |= self.host_devices.answered(&a.response);
        }
        if self.host_devices.wanted(self.host.is_up()) {
            let sent = self.host.call_tracked(jait_proto::control::Call::ListDevices, Pending::Devices);
            if sent.is_none() {
                self.host_devices.unsent();
            }
        }
        if changed {
            self.sync_devices_form();
        }
    }

    /// ADR 0012: keeps the Host's Rails registration in step with sign-in,
    /// so the Host can report Needs you to Rails for the phone. Asks the Host
    /// after a connect or a Settings save, then registers or clears.
    pub(super) fn host_rails_step(&mut self, answers: &[Answer]) -> iced::Task<super::Message> {
        use crate::host_client::rails::Step;
        for a in answers.iter().filter(|a| a.pending == Pending::Rails) {
            self.host_rails.answered(&a.response);
        }
        let base = self.config.api_base_url.trim().to_string();
        let token = self.config.api_token.clone().unwrap_or_default();
        let signed_in = !base.is_empty() && !token.trim().is_empty();
        match self.host_rails.next(self.host.is_up(), signed_in.then_some(base.as_str())) {
            None => iced::Task::none(),
            Some(Step::Ask) => {
                if self.host.call_tracked(Call::Rails {}, Pending::Rails).is_none() {
                    self.host_rails.unsent();
                }
                iced::Task::none()
            }
            Some(Step::Clear) => {
                if let Some(h) = self.host.handle() {
                    h.call(Call::ClearRails {});
                }
                iced::Task::none()
            }
            Some(Step::Register { base_url }) => {
                let Ok(client) = crate::api::ApiClient::new(base_url.clone(), token) else {
                    self.host_rails.registered(false);
                    return iced::Task::none();
                };
                iced::Task::perform(
                    async move { crate::api::hosts::register(&client, None).await.map_err(|e| e.to_string()) },
                    move |r| super::Message::HostRailsRegistered(base_url.clone(), r),
                )
            }
        }
    }

    /// Rails registered the Host: hand the id and token to the Host, which
    /// starts reporting at once.
    pub(super) fn host_rails_registered(
        &mut self,
        base_url: String,
        result: Result<crate::api::hosts::Registered, String>,
    ) {
        match (result, self.host.handle()) {
            (Ok(reg), Some(h)) => {
                h.call(Call::SetRails { host_id: reg.host_id, token: reg.token, base_url });
                self.host_rails.registered(true);
            }
            (Ok(_), None) => {
                // The link dropped meanwhile; the next connect asks again (Rails
                // rotates nothing for an unused registration, it just lingers).
                self.host_rails.registered(false);
            }
            (Err(why), _) => {
                eprintln!("Terminal Host: could not register with Rails: {why}");
                self.host_rails.registered(false);
            }
        }
    }

    /// Copies the Host's device list into the open Settings form.
    pub(super) fn sync_devices_form(&mut self) {
        let list = self.host_devices.list().map(|l| l.to_vec());
        if let Some(form) = self.settings_form.as_mut() {
            form.devices = list;
        }
    }
}
