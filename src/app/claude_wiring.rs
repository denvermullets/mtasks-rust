//! Wires the Claude watcher (project 348) into the app. The watcher runs on
//! its own clock and only messages `update` when something changed.

use iced::Task;

use super::App;
use crate::claude::watcher::{Command, Event, Output};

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
            Output::Ready(sender) => self.claude_watcher = Some(sender),
            Output::Event(Event::SessionsChanged { live, .. }) => self.claude_live = live,
            Output::Event(Event::UsageChanged(state)) => self.claude_usage = state,
            Output::Event(Event::BackfillProgress(p)) => {
                self.claude_backfill = (p.done < p.total).then_some(p);
            }
            // Transcript rows and gauges: consumed by the Claude pane (JRST-702 chain).
            Output::Event(_) => {}
        }
        Task::none()
    }
}
