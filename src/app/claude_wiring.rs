//! Wires the Claude watcher (project 348) into the app. The watcher runs on
//! its own clock and only messages `update` when something changed.

use iced::Task;

use super::App;
use crate::claude::watcher::{Event, Output};

impl App {
    /// A message from the watcher's subscription.
    pub(super) fn claude_output(&mut self, output: Output) -> Task<super::Message> {
        match output {
            Output::Ready(sender) => self.claude_watcher = Some(sender),
            Output::Event(Event::SessionsChanged { live, .. }) => self.claude_live = live,
        }
        Task::none()
    }
}
