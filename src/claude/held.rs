//! The Transcript rows the Claude panels hold (project 348): compact rows per
//! session (and per drilled-in Subagent), kept only while a pane shows them.
//! The watcher sends rows only for sessions in `SetScreen`; this store takes
//! them in, and `retain` lets go of everything no pane shows any more.
//!
//! Rows live behind an `Arc`, so a view takes a handle without copying them
//! (the one live handle is dropped when the frame is, so `Arc::make_mut`
//! never copies in practice).

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use crate::claude::transcript::rows::Row;
use crate::claude::watcher::{SubagentGauges, SubagentRef, TranscriptRows};

/// One Transcript's rows in file order (`rows[i].seq() == i`), with where
/// each turn starts so a view slices turns without regrouping.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct HeldRows {
    rows: Vec<Row>,
    /// Index of the first row of each turn: a prompt, or row 0 when steps
    /// precede any prompt.
    starts: Vec<usize>,
}

/// Turns built when a Transcript opens (the newest).
pub const INITIAL_TURNS: usize = 10;
/// Turns one "Show N earlier turns" adds.
pub const REVEAL_CHUNK: usize = 40;

/// One turn: its prompt row (if any) and the step rows under it.
#[derive(Debug, Clone, Copy)]
pub struct TurnSlice<'a> {
    pub prompt: Option<&'a Row>,
    pub steps: &'a [Row],
}

impl HeldRows {
    /// Takes in one watcher event. True if rows were appended.
    pub fn apply(&mut self, ev: &TranscriptRows) -> bool {
        if ev.reset {
            self.rows.clear();
            self.starts.clear();
        }
        for row in &ev.appended {
            let seq = row.seq();
            if seq < self.rows.len() {
                self.rows[seq] = row.clone();
                continue;
            }
            if matches!(row, Row::Prompt { .. }) || self.starts.is_empty() {
                self.starts.push(self.rows.len());
            }
            self.rows.push(row.clone());
        }
        for row in &ev.updated {
            if let Some(slot) = self.rows.get_mut(row.seq()) {
                *slot = row.clone();
            }
        }
        !ev.appended.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn turn_count(&self) -> usize {
        self.starts.len()
    }

    pub fn turn(&self, i: usize) -> Option<TurnSlice<'_>> {
        let start = *self.starts.get(i)?;
        let end = self.starts.get(i + 1).copied().unwrap_or(self.rows.len());
        let first = &self.rows[start];
        Some(match first {
            Row::Prompt { .. } => TurnSlice { prompt: Some(first), steps: &self.rows[start + 1..end] },
            Row::Step { .. } => TurnSlice { prompt: None, steps: &self.rows[start..end] },
        })
    }

    /// The text of the session's first prompt (truncated like every row).
    pub fn first_prompt(&self) -> Option<&str> {
        self.rows.iter().find_map(|r| match r {
            Row::Prompt { text, .. } => Some(text.as_str()),
            _ => None,
        })
    }
}

/// A Transcript on screen: a session's main thread or one of its Subagents.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key {
    pub session_id: String,
    pub agent_id: Option<String>,
}

impl Key {
    pub fn main(session_id: &str) -> Key {
        Key { session_id: session_id.to_string(), agent_id: None }
    }

    pub fn agent(session_id: &str, agent_id: &str) -> Key {
        Key { session_id: session_id.to_string(), agent_id: Some(agent_id.to_string()) }
    }
}

/// A handle on held rows that compares by identity of the rows.
#[derive(Debug, Clone, Default)]
pub struct Held(pub Option<Arc<HeldRows>>);

impl PartialEq for Held {
    fn eq(&self, other: &Held) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}

impl Held {
    pub fn get(&self) -> Option<&HeldRows> {
        self.0.as_deref()
    }
}

/// The scroll area's live offset, written by the view on every scroll event
/// (an atomic store: no message, no `update`) and read when the app needs it
/// (leaving for a Subagent and coming back).
#[derive(Debug, Clone, Default)]
pub struct ScrollTrack(Arc<std::sync::atomic::AtomicU32>);

impl ScrollTrack {
    pub fn set(&self, offset: f32) {
        self.0.store(offset.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(std::sync::atomic::Ordering::Relaxed))
    }
}

impl PartialEq for ScrollTrack {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// How the reader left one Transcript's scroll area.
#[derive(Debug, Clone, PartialEq)]
pub struct ScrollUi {
    /// Turns revealed beyond the newest ones (JRST-723).
    pub extra_turns: usize,
    /// Scrolled to the end: new rows keep it there. Otherwise the reader's
    /// position is left alone.
    pub at_bottom: bool,
    /// Absolute offset, to come back to.
    pub offset: f32,
    /// The offset as of the last scroll event, whether or not it was messaged.
    pub track: ScrollTrack,
}

impl Default for ScrollUi {
    fn default() -> Self {
        ScrollUi { extra_turns: 0, at_bottom: true, offset: 0.0, track: ScrollTrack::default() }
    }
}

/// Per-session view state, dropped when no pane shows the session.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionUi {
    /// The Subagent whose Transcript replaces the session's (JRST-724).
    pub drill: Option<String>,
    pub main: ScrollUi,
    /// The drilled-in Subagent's scroll state.
    pub sub: ScrollUi,
}

impl SessionUi {
    /// The scroll state of what the pane shows now.
    pub fn current(&self) -> &ScrollUi {
        if self.drill.is_some() { &self.sub } else { &self.main }
    }

    pub fn current_mut(&mut self) -> &mut ScrollUi {
        if self.drill.is_some() { &mut self.sub } else { &mut self.main }
    }
}

/// Everything the panes hold for Transcripts.
#[derive(Debug, Default)]
pub struct Transcripts {
    held: HashMap<Key, Arc<HeldRows>>,
    ui: HashMap<String, SessionUi>,
    /// Sessions some pane shows. Rows for any other are ignored.
    wanted: BTreeSet<String>,
    /// Figures of the drilled-in Subagents, by session.
    stats: HashMap<String, SubagentGauges>,
    /// Ended sessions whose transcript file was found gone, and those asked.
    gone: BTreeSet<String>,
    file_checked: BTreeSet<String>,
}

impl Transcripts {
    /// What the panes show now: drop everything else. `archive_open` is the
    /// session whose Transcript the Session archive Tab shows, if any; it is
    /// held like a pane's.
    pub fn retain(&mut self, sessions: &[String], archive_open: Option<&str>) {
        self.wanted = sessions.iter().cloned().chain(archive_open.map(str::to_string)).collect();
        self.held.retain(|k, _| self.wanted.contains(&k.session_id));
        self.ui.retain(|id, _| self.wanted.contains(id));
        self.stats.retain(|id, _| self.wanted.contains(id));
    }

    /// Takes in an event. Returns its key and whether the view should be
    /// kept at the end (rows were appended and it was at the end).
    pub fn apply(&mut self, ev: &TranscriptRows) -> Option<(Key, bool)> {
        if !self.wanted.contains(&ev.session_id) {
            return None;
        }
        let key = Key { session_id: ev.session_id.clone(), agent_id: ev.agent_id.clone() };
        if let Some(agent) = &key.agent_id {
            // Only the drilled-in Subagent's rows are held.
            if self.ui.get(&key.session_id).and_then(|u| u.drill.as_deref()) != Some(agent.as_str()) {
                return None;
            }
        }
        let held = self.held.entry(key.clone()).or_default();
        let appended = Arc::make_mut(held).apply(ev);
        let at_bottom = self.ui_mut(&key.session_id).current().at_bottom;
        Some((key, appended && at_bottom))
    }

    pub fn ui_mut(&mut self, session_id: &str) -> &mut SessionUi {
        self.ui.entry(session_id.to_string()).or_default()
    }

    /// A copy of the session's view state, for a view to carry.
    pub fn ui_of(&self, session_id: &str) -> SessionUi {
        self.ui.get(session_id).cloned().unwrap_or_default()
    }

    /// A handle on a Transcript's rows (empty until the watcher sends them).
    pub fn rows(&self, key: &Key) -> Held {
        Held(self.held.get(key).cloned())
    }

    /// "Show N earlier turns": builds up to `REVEAL_CHUNK` more turns of the
    /// session's Transcript.
    pub fn show_earlier(&mut self, session_id: &str) {
        let key = match self.ui.get(session_id).and_then(|u| u.drill.as_deref()) {
            Some(agent) => Key::agent(session_id, agent),
            None => Key::main(session_id),
        };
        let total = self.held.get(&key).map_or(0, |h| h.turn_count());
        let scroll = self.ui_mut(session_id).current_mut();
        let hidden = total.saturating_sub(INITIAL_TURNS + scroll.extra_turns);
        scroll.extra_turns += hidden.min(REVEAL_CHUNK);
    }

    /// Opens a Subagent's Transcript in the session's pane. Its rows come
    /// from the watcher (a reset event), so any old copy goes.
    pub fn drill_in(&mut self, session_id: &str, agent_id: &str) {
        self.drop_subagent(session_id);
        let ui = self.ui_mut(session_id);
        ui.drill = Some(agent_id.to_string());
        ui.sub = ScrollUi::default();
    }

    /// Back to the session; its scroll state was kept.
    pub fn back(&mut self, session_id: &str) {
        self.drop_subagent(session_id);
        self.ui_mut(session_id).drill = None;
    }

    fn drop_subagent(&mut self, session_id: &str) {
        self.held.retain(|k, _| !(k.session_id == session_id && k.agent_id.is_some()));
        self.stats.remove(session_id);
    }

    /// The Subagents whose Transcript is open, for `SetSubagentsOnScreen`.
    pub fn drilled(&self) -> Vec<SubagentRef> {
        let mut v: Vec<SubagentRef> = self
            .ui
            .iter()
            .filter(|(id, _)| self.wanted.contains(*id))
            .filter_map(|(id, u)| Some(SubagentRef { session_id: id.clone(), agent_id: u.drill.clone()? }))
            .collect();
        v.sort();
        v
    }

    /// Takes in the figures of the drilled-in Subagent (others are ignored).
    pub fn apply_stats(&mut self, g: &SubagentGauges) {
        let session = &g.gauges.session_id;
        if self.ui.get(session).and_then(|u| u.drill.as_deref()) == Some(g.agent_id.as_str()) {
            self.stats.insert(session.clone(), g.clone());
        }
    }

    pub fn stats(&self, session_id: &str) -> Option<SubagentGauges> {
        self.stats.get(session_id).cloned()
    }

    pub fn first_prompt(&self, session_id: &str) -> Option<&str> {
        self.held.get(&Key::main(session_id))?.first_prompt()
    }

    /// True once per session: its file has not been looked for yet.
    pub fn needs_file_check(&mut self, session_id: &str) -> bool {
        self.file_checked.insert(session_id.to_string())
    }

    /// Records whether Claude Code still keeps the session's file.
    pub fn set_gone(&mut self, session_id: &str, gone: bool) {
        if gone {
            self.gone.insert(session_id.to_string());
        } else {
            self.gone.remove(session_id);
        }
    }

    pub fn is_gone(&self, session_id: &str) -> bool {
        self.gone.contains(session_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::transcript::rows::Step;

    fn prompt(seq: usize, text: &str) -> Row {
        Row::Prompt { seq, text: text.into(), time: None, duration_ms: None }
    }

    fn step(seq: usize) -> Row {
        Row::Step { seq, time: None, step: Step::Think }
    }

    fn ev(session: &str, reset: bool, appended: Vec<Row>, updated: Vec<Row>) -> TranscriptRows {
        TranscriptRows { session_id: session.into(), agent_id: None, reset, appended, updated }
    }

    #[test]
    fn rows_group_into_turns_without_regrouping() {
        let mut h = HeldRows::default();
        h.apply(&ev("s", true, vec![step(0), prompt(1, "a"), step(2), step(3), prompt(4, "b")], vec![]));
        assert_eq!(h.turn_count(), 3);
        assert!(h.turn(0).unwrap().prompt.is_none());
        assert_eq!(h.turn(1).unwrap().steps.len(), 2);
        assert_eq!(h.turn(2).unwrap().steps.len(), 0);
        assert_eq!(h.first_prompt(), Some("a"));
    }

    #[test]
    fn appends_extend_and_updates_replace_by_seq() {
        let mut h = HeldRows::default();
        h.apply(&ev("s", true, vec![prompt(0, "a"), step(1)], vec![]));
        let more = h.apply(&ev("s", false, vec![step(2), prompt(3, "b")], vec![prompt(0, "a2")]));
        assert!(more);
        assert_eq!(h.rows().len(), 4);
        assert_eq!(h.turn_count(), 2);
        assert_eq!(h.first_prompt(), Some("a2"));
        assert!(!h.apply(&ev("s", false, vec![], vec![step(1)])));
    }

    #[test]
    fn a_reset_replaces_what_is_held() {
        let mut h = HeldRows::default();
        h.apply(&ev("s", true, vec![prompt(0, "a"), step(1)], vec![]));
        h.apply(&ev("s", true, vec![prompt(0, "z")], vec![]));
        assert_eq!(h.rows().len(), 1);
        assert_eq!(h.turn_count(), 1);
    }

    #[test]
    fn rows_are_held_only_while_a_pane_shows_the_session() {
        let mut t = Transcripts::default();
        assert!(t.apply(&ev("s", true, vec![prompt(0, "a")], vec![])).is_none());
        t.retain(&["s".to_string()], None);
        let (key, keep_end) = t.apply(&ev("s", true, vec![prompt(0, "a")], vec![])).unwrap();
        assert_eq!(key, Key::main("s"));
        assert!(keep_end);
        assert_eq!(t.first_prompt("s"), Some("a"));
        t.retain(&[], None);
        assert!(t.rows(&Key::main("s")).get().is_none());
    }

    #[test]
    fn the_archive_transcript_is_held_like_a_panes() {
        let mut t = Transcripts::default();
        t.retain(&[], Some("a"));
        assert!(t.apply(&ev("a", true, vec![prompt(0, "x")], vec![])).is_some());
        assert!(t.apply(&ev("b", true, vec![prompt(0, "x")], vec![])).is_none());
        t.retain(&[], None);
        assert!(t.rows(&Key::main("a")).get().is_none());
    }

    #[test]
    fn earlier_turns_are_revealed_a_chunk_at_a_time() {
        let mut t = Transcripts::default();
        t.retain(&["s".to_string()], None);
        let rows: Vec<Row> = (0..100).map(|i| prompt(i, "p")).collect();
        t.apply(&ev("s", true, rows, vec![]));
        t.show_earlier("s");
        assert_eq!(t.ui_of("s").main.extra_turns, REVEAL_CHUNK);
        t.show_earlier("s");
        t.show_earlier("s");
        // 100 turns: 10 + 40 + 40 + 10 left over, never more than exist.
        assert_eq!(t.ui_of("s").main.extra_turns, 90);
    }

    #[test]
    fn drilling_in_holds_only_that_subagents_rows_and_back_keeps_the_scroll() {
        let mut t = Transcripts::default();
        t.retain(&["s".to_string()], None);
        let sub = |agent: &str| TranscriptRows {
            session_id: "s".into(),
            agent_id: Some(agent.into()),
            reset: true,
            appended: vec![prompt(0, "x")],
            updated: vec![],
        };
        assert!(t.apply(&sub("A1")).is_none());
        t.ui_mut("s").current_mut().offset = 300.0;
        t.ui_mut("s").current_mut().at_bottom = false;
        t.drill_in("s", "A1");
        assert_eq!(t.drilled(), vec![SubagentRef { session_id: "s".into(), agent_id: "A1".into() }]);
        assert!(t.apply(&sub("A2")).is_none());
        assert!(t.apply(&sub("A1")).is_some());
        assert!(t.rows(&Key::agent("s", "A1")).get().is_some());
        t.back("s");
        assert!(t.drilled().is_empty());
        assert!(t.rows(&Key::agent("s", "A1")).get().is_none());
        assert_eq!(t.ui_of("s").current().offset, 300.0);
        assert!(!t.ui_of("s").current().at_bottom);
    }

    #[test]
    fn a_reader_who_scrolled_up_is_not_pulled_down() {
        let mut t = Transcripts::default();
        t.retain(&["s".to_string()], None);
        t.ui_mut("s").current_mut().at_bottom = false;
        let (_, keep_end) = t.apply(&ev("s", true, vec![prompt(0, "a")], vec![])).unwrap();
        assert!(!keep_end);
    }
}
