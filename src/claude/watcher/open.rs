//! A session the app shows right now: its Transcript is tailed and turned
//! into rows, its Subagents are discovered and followed, only for as long as
//! something shows it (dropping the `OpenSession` drops the rows).

use super::gauges::{ContextHints, GaugeState};
use super::tail::{stamp, FileTail, NewLines, Stamp};
use super::Event;
use crate::claude::transcript::rows::{Delta, Row, RowBuilder};
use crate::claude::transcript::subagent::{agent_id_from_path, meta_path_for, read_meta_file};
use crate::claude::transcript::{SessionTally, SubagentMeta};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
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

/// Context, Cache and estimated cost of a Subagent whose own Transcript is
/// on screen (figures over its own file only, never the session's).
#[derive(Debug, Clone, PartialEq)]
pub struct SubagentGauges {
    pub agent_id: String,
    pub gauges: super::gauges::Gauges,
}

/// What `subagents/agent-<id>.meta.json` says about a Subagent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentInfo {
    pub agent_id: String,
    pub agent_type: Option<String>,
    pub description: Option<String>,
    pub model: Option<String>,
    /// The parent's `Agent` tool_use that started it.
    pub tool_use_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubagentChange {
    Started(SubagentInfo),
    Finished(SubagentInfo),
}

/// Subagents of a session on screen that started or finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentsChanged {
    pub session_id: String,
    pub changes: Vec<SubagentChange>,
}

/// A Subagent whose own Transcript is on screen.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SubagentRef {
    pub session_id: String,
    pub agent_id: String,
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

/// One Subagent file of the session, read for its totals and status.
struct SubFile {
    path: PathBuf,
    meta_path: PathBuf,
    tail: FileTail,
    meta_stamp: Option<Stamp>,
    meta: SubagentMeta,
    announced: bool,
    /// Seen on one poll without a meta file; announce it on the next anyway.
    waited: bool,
    finished_sent: bool,
}

/// A Subagent's Transcript on screen: its rows, read from the start.
struct SubView {
    tail: FileTail,
    builder: RowBuilder,
    sent_first: bool,
    gauges: GaugeState,
}

pub(super) struct OpenSession {
    pub session_id: String,
    /// When this session's file is next read, on the watcher's clock.
    pub next_read: Duration,
    /// The main transcript, once it exists on disk.
    main: Option<FileTail>,
    builder: RowBuilder,
    sent_first: bool,
    /// Per-Subagent totals; kept apart from the main thread's.
    tally: SessionTally,
    subs: BTreeMap<String, SubFile>,
    subs_stamp: Option<Stamp>,
    views: BTreeMap<String, SubView>,
    gauges: GaugeState,
}

impl OpenSession {
    pub fn new(session_id: String, next_read: Duration) -> Self {
        OpenSession {
            session_id,
            next_read,
            main: None,
            builder: RowBuilder::new(),
            sent_first: false,
            tally: SessionTally::default(),
            subs: BTreeMap::new(),
            subs_stamp: None,
            views: BTreeMap::new(),
            gauges: GaugeState::default(),
        }
    }

    /// Reads what is new, at most once per call, and returns the events.
    /// `path` is the main transcript if it can be found; `shown_subs` the
    /// Subagents of this session whose own Transcript is on screen. Every
    /// read is shown to `tap` as `NewLines` first: the single fan-out point.
    /// The bool is true when more is waiting and the next read should not
    /// be delayed.
    pub fn poll(
        &mut self,
        path: Option<PathBuf>,
        shown_subs: &BTreeSet<String>,
        hints: &ContextHints,
        tap: &mut dyn FnMut(&NewLines),
    ) -> (Vec<Event>, bool) {
        let mut events = Vec::new();
        let mut more = false;
        if self.main.is_none() {
            self.main = path.clone().map(FileTail::new);
        }
        let mut delta = Delta::default();
        let mut restarted = false;
        let mut usage_seen = false;
        if let Some(polled) = self.main.as_mut().and_then(FileTail::poll) {
            more |= polled.more;
            let main_path = self.main.as_ref().map(FileTail::path).expect("polled");
            tap(&NewLines {
                session_id: &self.session_id,
                path: main_path,
                range: polled.range.clone(),
                bytes: &polled.bytes,
                restarted: polled.restarted,
            });
            restarted = polled.restarted;
            if restarted {
                self.builder = RowBuilder::new();
                self.sent_first = false;
                self.tally = SessionTally::default();
                self.subs.clear();
                self.subs_stamp = None;
                self.gauges = GaugeState::default();
            }
            usage_seen = self.gauges.ingest(&polled.fed);
            self.tally.ingest(&polled.fed);
            delta = self.builder.feed(&polled.fed.lines);
        }
        let mut changes = Vec::new();
        if let Some(path) = &path {
            more |= self.follow_subagents(path, &mut delta, &mut changes, tap);
        }
        if !delta.appended.is_empty() || !delta.updated.is_empty() || restarted {
            let reset = !self.sent_first;
            self.sent_first = true;
            events.push(Event::TranscriptRows(TranscriptRows {
                session_id: self.session_id.clone(),
                agent_id: None,
                reset,
                appended: delta.appended,
                updated: delta.updated,
            }));
        }
        if !changes.is_empty() {
            events.push(Event::SubagentsChanged(SubagentsChanged {
                session_id: self.session_id.clone(),
                changes,
            }));
        }
        if usage_seen {
            if let Some(g) = self.gauges.changed(&self.session_id, hints) {
                events.push(Event::GaugesChanged(g));
            }
        }
        more |= self.poll_views(shown_subs, hints, &mut events);
        (events, more)
    }

    /// Looks at the `subagents/` folder next to the transcript (one `stat`
    /// unless it changed) and at each Subagent's files. Updates the parent's
    /// Subagent rows in `delta`.
    fn follow_subagents(
        &mut self,
        main: &Path,
        delta: &mut Delta,
        changes: &mut Vec<SubagentChange>,
        tap: &mut dyn FnMut(&NewLines),
    ) -> bool {
        let dir = main.with_extension("").join("subagents");
        let dir_stamp = stamp(&dir);
        if dir_stamp != self.subs_stamp {
            self.subs_stamp = dir_stamp;
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let file = entry.path();
                if file.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                    continue;
                }
                let Some(id) = agent_id_from_path(&file) else { continue };
                self.subs.entry(id).or_insert_with(|| SubFile {
                    meta_path: meta_path_for(&file),
                    tail: FileTail::new(file.clone()),
                    path: file,
                    meta_stamp: None,
                    meta: SubagentMeta::default(),
                    announced: false,
                    waited: false,
                    finished_sent: false,
                });
            }
        }
        let mut more = false;
        let ids: Vec<String> = self.subs.keys().cloned().collect();
        for id in ids {
            let Some(sub) = self.subs.get_mut(&id) else { continue };
            let mut changed = false;
            if !sub.finished_sent {
                let st = stamp(&sub.meta_path);
                if st != sub.meta_stamp {
                    sub.meta_stamp = st;
                    sub.meta = read_meta_file(&sub.meta_path);
                    self.tally.set_meta(&id, sub.meta.clone());
                    changed = true;
                }
            }
            if let Some(polled) = sub.tail.poll() {
                more |= polled.more;
                tap(&NewLines {
                    session_id: &self.session_id,
                    path: sub.tail.path(),
                    range: polled.range.clone(),
                    bytes: &polled.bytes,
                    restarted: polled.restarted,
                });
                self.tally.ingest(&polled.fed);
                changed = true;
            }
            let sub = &mut self.subs.get_mut(&id).expect("just read");
            if !sub.announced && (sub.meta_stamp.is_some() || sub.waited) {
                sub.announced = true;
                changes.push(SubagentChange::Started(info(&id, sub, &self.tally)));
            } else if !sub.announced {
                sub.waited = true;
            }
            if sub.announced && sub.meta.finished && !sub.finished_sent {
                sub.finished_sent = true;
                changes.push(SubagentChange::Finished(info(&id, sub, &self.tally)));
            }
            if changed {
                if let Some(row) = self.tally.subagents.get(&id).and_then(|s| self.builder.link_subagent(s)) {
                    put_row(delta, row);
                }
            }
        }
        more
    }

    /// Opens and drops Subagent Transcripts to match the screen; one rows
    /// event per Subagent that has something new.
    fn poll_views(&mut self, shown: &BTreeSet<String>, hints: &ContextHints, events: &mut Vec<Event>) -> bool {
        self.views.retain(|id, _| shown.contains(id));
        let mut more = false;
        for id in shown {
            let Some(sub) = self.subs.get(id) else { continue };
            let view = self.views.entry(id.clone()).or_insert_with(|| SubView {
                tail: FileTail::new(sub.path.clone()),
                builder: RowBuilder::for_subagent(),
                sent_first: false,
                gauges: GaugeState::for_subagent(),
            });
            let Some(polled) = view.tail.poll() else { continue };
            more |= polled.more;
            if polled.restarted {
                view.builder = RowBuilder::for_subagent();
                view.sent_first = false;
                view.gauges = GaugeState::for_subagent();
            }
            let usage_seen = view.gauges.ingest(&polled.fed);
            let delta = view.builder.feed(&polled.fed.lines);
            if usage_seen {
                if let Some(g) = view.gauges.changed(&self.session_id, hints) {
                    events.push(Event::SubagentGauges(SubagentGauges { agent_id: id.clone(), gauges: g }));
                }
            }
            if delta.appended.is_empty() && delta.updated.is_empty() && !polled.restarted {
                continue;
            }
            let reset = !view.sent_first;
            view.sent_first = true;
            events.push(Event::TranscriptRows(TranscriptRows {
                session_id: self.session_id.clone(),
                agent_id: Some(id.clone()),
                reset,
                appended: delta.appended,
                updated: delta.updated,
            }));
        }
        more
    }
}

fn info(id: &str, sub: &SubFile, tally: &SessionTally) -> SubagentInfo {
    SubagentInfo {
        agent_id: id.to_string(),
        agent_type: sub.meta.agent_type.clone(),
        description: sub.meta.description.clone(),
        model: tally.subagents.get(id).and_then(|s| s.model()).map(str::to_string),
        tool_use_id: sub.meta.tool_use_id.clone(),
    }
}
