//! A session the app shows right now: its Transcript is tailed and turned
//! into rows, only for as long as something shows it (dropping the
//! `OpenSession` drops the rows).

use super::tail::{FileTail, NewLines};
use super::Event;
use crate::claude::transcript::rows::{Delta, Row, RowBuilder};
use std::path::PathBuf;
use std::time::Duration;

/// New Transcript rows for a session's main thread (`agent_id: None`) or for
/// one Subagent, at most one event per tick per Transcript.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptRows {
    pub session_id: String,
    pub agent_id: Option<String>,
    /// The first batch after the Transcript was opened (or after the file was
    /// rewritten): replace whatever rows are held instead of appending.
    pub reset: bool,
    /// Rows that did not exist before, in order.
    pub appended: Vec<Row>,
    /// Existing rows that changed (a Bash exit, a Subagent's status), by `seq`.
    pub updated: Vec<Row>,
}

/// Puts `row` into `delta`: over the same row if the delta already has it.
pub(super) fn put_row(delta: &mut Delta, row: Row) {
    let seq = row.seq();
    for list in [&mut delta.appended, &mut delta.updated] {
        if let Some(slot) = list.iter_mut().find(|r| r.seq() == seq) {
            *slot = row;
            return;
        }
    }
    delta.updated.push(row);
}

pub(super) struct OpenSession {
    pub session_id: String,
    /// When this session's file is next read, on the watcher's clock.
    pub next_read: Duration,
    /// The main transcript, once it exists on disk.
    main: Option<FileTail>,
    builder: RowBuilder,
    sent_first: bool,
}

impl OpenSession {
    pub fn new(session_id: String, next_read: Duration) -> Self {
        OpenSession { session_id, next_read, main: None, builder: RowBuilder::new(), sent_first: false }
    }

    /// Reads what is new, at most once per call, and returns the events.
    /// `path` is the main transcript if it can be found. Every read is shown
    /// to `tap` as `NewLines` first: the single fan-out point. The bool is
    /// true when more is waiting and the next read should not be delayed.
    pub fn poll(&mut self, path: Option<PathBuf>, tap: &mut dyn FnMut(&NewLines)) -> (Vec<Event>, bool) {
        let mut events = Vec::new();
        let mut more = false;
        if self.main.is_none() {
            self.main = path.map(FileTail::new);
        }
        let mut delta = Delta::default();
        let mut reset = false;
        let mut restarted = false;
        if let Some(polled) = self.main.as_mut().and_then(FileTail::poll) {
            more |= polled.more;
            tap(&NewLines {
                session_id: &self.session_id,
                agent_id: None,
                fed: &polled.fed,
                restarted: polled.restarted,
            });
            restarted = polled.restarted;
            if polled.restarted {
                self.builder = RowBuilder::new();
                self.sent_first = false;
            }
            reset = !self.sent_first;
            delta = self.builder.feed(&polled.fed.lines);
        }
        if !delta.appended.is_empty() || !delta.updated.is_empty() || restarted {
            self.sent_first = true;
            events.push(Event::TranscriptRows(TranscriptRows {
                session_id: self.session_id.clone(),
                agent_id: None,
                reset,
                appended: delta.appended,
                updated: delta.updated,
            }));
        }
        (events, more)
    }
}
