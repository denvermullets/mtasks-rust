//! Wires the Claude watcher (project 348) into the app. The watcher runs on
//! its own clock and only messages `update` when something changed.
//!
//! Two things go the other way, each only when it changes (never per frame):
//! the Terminals' foreground pids and focus (`SetTerminals`), and what Claude
//! panes show (`SetScreen`).

use iced::Task;

use super::App;
use crate::claude::watcher::{Command, Event, Output};
use crate::views::claude_panel::transcript;

impl App {
    /// Tells the running watcher something; dropped until it has started.
    pub(super) fn claude_send(&self, command: Command) {
        if let Some(sender) = &self.claude_watcher {
            sender.send(command);
        }
    }

    /// A message from the watcher's subscription.
    pub(super) fn claude_output(&mut self, output: Output) -> Task<super::Message> {
        match output {
            Output::Ready(sender) => {
                self.claude_watcher = Some(sender);
                // Whatever was decided before it started.
                self.claude_sent_terminals.clear();
                self.claude_sent_screen = None;
                self.claude_sent_subs.clear();
                return self.claude_sync();
            }
            Output::Event(Event::SessionsChanged { live, .. }) => {
                self.claude_live = live;
                return self.claude_sync();
            }
            Output::Event(Event::UsageChanged(state)) => {
                self.claude_usage = state;
                return self.claude_schedule_usage_wake();
            }
            Output::Event(Event::TranscriptRows(rows)) => return self.claude_rows(&rows),
            Output::Event(Event::SubagentGauges(g)) => self.claude_transcripts.apply_stats(&g),
            Output::Event(Event::GaugesChanged(gauges)) => self.claude_gauges.set(gauges),
            Output::Event(Event::BackfillProgress(p)) => {
                self.claude_backfill = (p.done < p.total).then_some(p);
            }
            Output::Event(_) => {}
        }
        Task::none()
    }

    /// One sleep until the Usage bar's text next changes by itself (the
    /// reading going stale, a window resetting); none when nothing will.
    /// Older sleeps are dropped by the generation. No periodic timer.
    pub(super) fn claude_schedule_usage_wake(&mut self) -> Task<super::Message> {
        self.claude_usage_wake_gen += 1;
        let generation = self.claude_usage_wake_gen;
        let now_ms = chrono::Utc::now().timestamp_millis();
        match crate::views::status_bar::next_text_change_ms(&self.claude_usage, now_ms) {
            Some(at) => {
                let wait = std::time::Duration::from_millis((at - now_ms).max(0) as u64);
                Task::perform(async move { tokio::time::sleep(wait).await }, move |()| super::Message::ClaudeUsageWake(generation))
            }
            None => Task::none(),
        }
    }

    /// Takes in new Transcript rows. A session's first prompt names its
    /// card; a view that was at the end stays there.
    fn claude_rows(&mut self, rows: &crate::claude::watcher::TranscriptRows) -> Task<super::Message> {
        let Some((key, keep_end)) = self.claude_transcripts.apply(rows) else { return Task::none() };
        if key.agent_id.is_none() {
            if let Some(prompt) = self.claude_transcripts.first_prompt(&key.session_id).map(str::to_string) {
                self.claude_panel_ui.set_first_prompt(&key.session_id, &prompt);
            }
        }
        if keep_end {
            return iced::widget::operation::snap_to_end(transcript::scroll_id(&key.session_id));
        }
        Task::none()
    }

    /// The reader acted on a Transcript.
    pub(super) fn claude_transcript_msg(&mut self, msg: transcript::Msg) -> Task<super::Message> {
        match msg {
            transcript::Msg::ShowEarlier(session_id) => self.claude_transcripts.show_earlier(&session_id),
            transcript::Msg::Drill { session_id, agent_id } => {
                self.claude_transcripts.drill_in(&session_id, &agent_id);
                self.claude_sync_subagents();
                return iced::widget::operation::snap_to_end(transcript::scroll_id(&session_id));
            }
            transcript::Msg::Back(session_id) => {
                self.claude_transcripts.back(&session_id);
                self.claude_sync_subagents();
                // Back where the reader left the session.
                let scroll = self.claude_transcripts.ui_mut(&session_id).current().clone();
                let id = transcript::scroll_id(&session_id);
                return if scroll.at_bottom {
                    iced::widget::operation::snap_to_end(id)
                } else {
                    iced::widget::operation::scroll_to(
                        id,
                        iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: scroll.track.get() },
                    )
                };
            }
            transcript::Msg::Scrolled { session_id, offset, at_bottom } => {
                let scroll = self.claude_transcripts.ui_mut(&session_id).current_mut();
                scroll.offset = offset;
                scroll.at_bottom = at_bottom;
            }
        }
        Task::none()
    }

    /// What `panel_view` needs to draw the Claude panel.
    pub(super) fn claude_feed(&self) -> crate::claude::panel::Feed<'_> {
        crate::claude::panel::Feed {
            live: &self.claude_live,
            ui: &self.claude_panel_ui,
            now_ms: chrono::Utc::now().timestamp_millis(),
            home: self.user_home.as_deref(),
            transcripts: &self.claude_transcripts,
            gauges: &self.claude_gauges,
        }
    }

    /// Brings the watcher and the panes up to date with the Terminals: send
    /// `SetTerminals` and `SetScreen` if they changed, and let the panes
    /// follow. Cheap (a `tcgetpgrp` per Terminal), and called only after a
    /// message that can change focus or a foreground program.
    pub(super) fn claude_sync(&mut self) -> Task<super::Message> {
        self.host_foreground_ask();
        let active = self.active_tab_id();
        let terminals = self.terminals.claude_terminals(active, &self.parked_tabs, self.host_foreground.pids());
        let now_ms = chrono::Utc::now().timestamp_millis();
        self.claude_panel_ui.sync(&terminals, &self.claude_live, now_ms);
        if terminals != self.claude_sent_terminals {
            self.claude_sent_terminals = terminals.clone();
            self.claude_send(Command::SetTerminals(terminals));
        }
        self.claude_sync_screen();
        self.claude_load_archived()
    }

    /// JRST-833: asks the Host for foreground pids when its roster moved or
    /// the open Terminals changed (see `host_client::foreground`). Only
    /// while the link is up; no timer.
    fn host_foreground_ask(&mut self) {
        let ids = crate::host_client::foreground::open_ids(self.host.roster().entries());
        let up = self.host.is_up() && self.host.roster().is_loaded();
        let revision = self.host.roster().revision();
        if let Some(terminal_ids) = self.host_foreground.wanted(up, revision, ids) {
            let sent = self.host.call_tracked(
                jait_proto::control::Call::ForegroundPid { terminal_ids },
                crate::host_client::Pending::Foreground,
            );
            if sent.is_none() {
                self.host_foreground.reset();
            }
        }
    }

    /// Takes the Host's pid answers; true when one arrived (the roster may
    /// have moved meanwhile, so the caller syncs again, which re-asks).
    pub(super) fn host_foreground_step(&mut self, answers: &[crate::host_client::Answer]) -> bool {
        let mut changed = false;
        for a in answers.iter().filter(|a| a.pending == crate::host_client::Pending::Foreground) {
            self.host_foreground.answered(&a.response);
            changed = true;
        }
        changed
    }

    /// A pinned panel whose session this run never saw (it ended while the
    /// app was closed) loads its card from the Session archive: one read per
    /// id, on a worker thread, never on the UI thread.
    fn claude_load_archived(&mut self) -> Task<super::Message> {
        let pinned: Option<String> = match self.terminals.claude_screen() {
            Some(crate::terminal::claude_panel::ClaudeMode::Pinned(id)) => Some(id),
            _ => None,
        };
        // An ended pinned session whose file Claude Code swept shows "no
        // longer kept" instead of an empty Transcript: one look per session.
        let ended: Vec<String> = pinned
            .iter()
            .filter(|id| self.claude_panel_ui.card(id).is_some_and(|c| c.is_frozen()))
            .filter(|id| self.claude_transcripts.needs_file_check(id))
            .cloned()
            .collect();
        let checks = ended.into_iter().map(|id| {
            let home = self.claude_paths.home.clone();
            Task::perform(
                async move {
                    let found = {
                        let id = id.clone();
                        tokio::task::spawn_blocking(move || crate::claude::kept::check(&home, None, &id, 0))
                            .await
                            .ok()
                    };
                    (id, found == Some(crate::claude::kept::Kept::Gone))
                },
                |(id, gone)| super::Message::ClaudeFileGone(id, gone),
            )
        });
        let wanted = self.claude_panel_ui.archive_wanted(pinned.as_deref());
        Task::batch(checks.chain(wanted.into_iter().map(|id| {
            Task::perform(
                async move {
                    let row = crate::db::connection::open()
                        .and_then(|c| crate::db::claude_archive::get_session(&c, &id))
                        .ok()
                        .flatten();
                    (id, row)
                },
                |(id, row)| super::Message::ClaudeArchived(id, row.map(Box::new)),
            )
        })))
    }

    /// The archive's answer for a pinned pane's session.
    pub(super) fn claude_archived(
        &mut self,
        id: String,
        row: Option<Box<crate::db::claude_archive::ClaudeSession>>,
    ) -> Task<super::Message> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        self.claude_panel_ui.archive_loaded(&id, row.as_deref(), now_ms);
        Task::none()
    }

    /// `SetSubagentsOnScreen`, when the drilled-in Subagents changed.
    fn claude_sync_subagents(&mut self) {
        let subs = self.claude_transcripts.drilled();
        if subs != self.claude_sent_subs {
            self.claude_sent_subs = subs.clone();
            self.claude_send(Command::SetSubagentsOnScreen(subs));
        }
    }

    /// `SetScreen`: the session the Claude panel shows, and whether the panel
    /// is showing. Told only while the panel is open and its Terminal panel
    /// is visible (`claude_screen`).
    pub(super) fn claude_sync_screen(&mut self) {
        use crate::terminal::claude_panel::ClaudeMode;
        let shown = self.terminals.claude_screen();
        let any = shown.is_some();
        let session: Option<String> = match shown {
            Some(ClaudeMode::Pinned(id)) => Some(id),
            Some(ClaudeMode::Following) => {
                self.active_tab_id().and_then(|tab| match self.claude_panel_ui.following(tab.uuid()) {
                    crate::claude::panel::FollowingView::Session { card, .. } => Some(card.session_id),
                    _ => None,
                })
            }
            None => None,
        };
        let mut sessions: Vec<String> = session.into_iter().collect();
        // Rows are held only for the session the panel shows, and the one the
        // Session archive's open Transcript shows.
        let archive_open = self.session_archive.transcript_open().map(str::to_string);
        self.claude_transcripts.retain(&sessions, archive_open.as_deref());
        sessions.extend(archive_open);
        sessions.sort();
        sessions.dedup();
        self.claude_sync_subagents();
        let screen = (sessions, any);
        if self.claude_sent_screen.as_ref() != Some(&screen) {
            self.claude_sent_screen = Some(screen.clone());
            self.claude_send(Command::SetScreen { sessions_on_screen: screen.0, any_claude_panel: screen.1 });
        }
    }
}
