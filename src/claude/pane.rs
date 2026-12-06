//! What Claude panes show (project 348): which session a following pane
//! tracks, the last-known card of every session seen, and the text of a
//! pane's header. Pure data, no Iced: the app feeds it the watcher's live
//! sessions and the Terminals' foreground pids, and the view reads it.
//!
//! A *following* pane is per tab (a tab has at most one), so its subject is
//! kept per tab. A *pinned* pane holds a session id in the pane tree; the
//! last-known card of that session is kept by id so the pane can go on
//! showing it after it ends.

use std::collections::{HashMap, HashSet};

use crate::db::claude_archive::ClaudeSession;

use super::watcher::{LiveSession, Status, TabRef, TerminalFg, TerminalPlace, TerminalRef};

/// The last-known state of one Claude session: what a pane's header shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub session_id: String,
    pub name: Option<String>,
    pub cwd: Option<String>,
    pub status: Option<Status>,
    /// Epoch milliseconds, as Claude Code wrote it.
    pub status_updated_at: Option<i64>,
    /// When we saw the session end (epoch ms); `None` while it is live.
    /// An ended card is frozen: the gauge strip reads `is_frozen`.
    pub ended_at_ms: Option<i64>,
    /// The session's first prompt: from the Session archive (a restored
    /// pinned card) or once its Transcript has been read. Names the session
    /// while it has no name.
    pub first_prompt: Option<String>,
}

impl Card {
    pub fn from_live(s: &LiveSession) -> Card {
        Card {
            session_id: s.session_id.clone(),
            name: s.name.clone(),
            cwd: s.cwd.clone(),
            status: s.status.clone(),
            status_updated_at: s.status_updated_at,
            ended_at_ms: None,
            first_prompt: None,
        }
    }

    /// An ended card made from the Session archive's row (a pinned pane
    /// restored after relaunch). Its end time is the archive's, else the
    /// session's start, else `now_ms`.
    pub fn from_archive(s: &ClaudeSession, now_ms: i64) -> Card {
        let ms = |t: &Option<String>| {
            t.as_deref().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| t.timestamp_millis())
        };
        Card {
            session_id: s.session_id.clone(),
            name: s.title.clone(),
            cwd: s.cwd.clone(),
            status: None,
            status_updated_at: None,
            ended_at_ms: Some(ms(&s.ended_at).or_else(|| ms(&s.started_at)).unwrap_or(now_ms)),
            first_prompt: s.first_prompt.clone(),
        }
    }

    pub fn is_live(&self) -> bool {
        self.ended_at_ms.is_none()
    }

    /// The session ended: its figures no longer move (the gauges freeze).
    pub fn is_frozen(&self) -> bool {
        !self.is_live()
    }

    /// The session's name; failing that its first prompt (when known),
    /// failing that its folder (shortened with `~`), failing that the start
    /// of its id.
    pub fn title(&self, home: Option<&str>) -> String {
        if let Some(name) = self.name.as_deref().filter(|n| !n.trim().is_empty()) {
            return name.to_string();
        }
        if let Some(p) = self.first_prompt.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
            let line = p.lines().next().unwrap_or(p);
            return line.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
        }
        if let Some(cwd) = self.cwd.as_deref().filter(|c| !c.is_empty()) {
            return shorten_home(cwd, home);
        }
        self.session_id.chars().take(8).collect()
    }

    /// "Working", "Idle" or "Waiting" (no elapsed time).
    pub fn status_word(&self) -> &str {
        match &self.status {
            Some(Status::Busy) => "Working",
            Some(Status::Waiting) => "Waiting",
            Some(Status::Shell) => "Running a command",
            Some(Status::Other(w)) => w,
            Some(Status::Idle) | None => "Idle",
        }
    }

    /// The header's status: "Working · 12m 40s", "Idle", "Waiting", or for
    /// an ended session "Ended · 14:32".
    pub fn status_text(&self, now_ms: i64) -> String {
        if self.ended_at_ms.is_some() {
            return ended_text(self.ended_at_ms);
        }
        let since = self.status_updated_at.map(|t| ((now_ms - t) / 1000).max(0));
        match (&self.status, since) {
            (Some(Status::Busy), Some(s)) => format!("Working · {}", elapsed(s)),
            (Some(Status::Busy), None) => "Working".to_string(),
            (Some(Status::Waiting), _) => "Waiting".to_string(),
            (Some(Status::Idle), _) | (None, _) => "Idle".to_string(),
            (Some(Status::Shell), _) => "Running a command".to_string(),
            (Some(Status::Other(word)), _) => capitalise(word),
        }
    }
}

/// "Ended · 14:32" (the local time it ended), or just "Ended" when unknown.
pub fn ended_text(at_ms: Option<i64>) -> String {
    use chrono::TimeZone;
    match at_ms.and_then(|ms| chrono::Local.timestamp_millis_opt(ms).single()) {
        Some(t) => format!("Ended · {}", t.format("%H:%M")),
        None => "Ended".to_string(),
    }
}

/// "40s", "12m 40s", "1h 05m".
pub fn elapsed(secs: i64) -> String {
    let secs = secs.max(0);
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h {:02}m", secs / 3600, secs % 3600 / 60)
    }
}

fn capitalise(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `path` with the home folder written `~`.
pub fn shorten_home(path: &str, home: Option<&str>) -> String {
    match home.filter(|h| !h.is_empty()) {
        Some(h) if path == h => "~".to_string(),
        Some(h) => match path.strip_prefix(h) {
            Some(rest) if rest.starts_with('/') => format!("~{rest}"),
            _ => path.to_string(),
        },
        None => path.to_string(),
    }
}

/// What a following pane shows now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FollowingView {
    /// The tab has had no Claude session in a Terminal yet.
    NoSession,
    Session {
        card: Card,
        /// Set when the focused Terminal isn't the one running this session
        /// (it runs no Claude, or this session ended): the Terminal the
        /// session was last seen in, for "Following · last from <Terminal>".
        last_from: Option<TerminalRef>,
    },
}

/// A tab's following pane's subject.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Follow {
    session_id: String,
    /// The Terminal the session ran in.
    from: TerminalRef,
    /// The tab's focused Terminal runs this very session.
    focused_runs_it: bool,
}

/// How many ended sessions' cards are kept for pinned panes to go on showing.
const ENDED_KEPT: usize = 32;

#[derive(Debug, Default)]
pub struct ClaudePanes {
    follow: HashMap<TabRef, Follow>,
    cards: HashMap<String, Card>,
    /// Ids whose archive row was asked for (once each, answered or not).
    archive_asked: HashSet<String>,
    /// Bumped on every change a pane shows, so the app can tell (and a
    /// drilled-in Subagent view can reset when the session changes).
    generation: u64,
}

impl ClaudePanes {
    /// Takes in the watcher's live list and the Terminals' state. Returns
    /// whether anything a pane shows changed.
    pub fn sync(&mut self, terminals: &[TerminalFg], live: &[LiveSession], now_ms: i64) -> bool {
        let before = (self.cards.clone(), self.follow.clone());
        for s in live {
            let mut card = Card::from_live(s);
            card.first_prompt = self.cards.get(&s.session_id).and_then(|c| c.first_prompt.clone());
            self.cards.insert(s.session_id.clone(), card);
        }
        for card in self.cards.values_mut() {
            if card.ended_at_ms.is_none() && !live.iter().any(|s| s.session_id == card.session_id) {
                card.ended_at_ms = Some(now_ms);
            }
        }
        self.prune_ended();
        let mut tabs: Vec<TabRef> = terminals.iter().map(|t| t.tab).collect();
        tabs.sort();
        tabs.dedup();
        for tab in tabs {
            self.follow_tab(tab, terminals, live);
        }
        let changed = before != (self.cards.clone(), self.follow.clone());
        if changed {
            self.generation += 1;
        }
        changed
    }

    fn follow_tab(&mut self, tab: TabRef, terminals: &[TerminalFg], live: &[LiveSession]) {
        let running_in = |terminal: TerminalRef| {
            let place = TerminalPlace { tab, terminal };
            live.iter().find(|s| s.terminal == Some(place))
        };
        let focused = terminals.iter().find(|t| t.tab == tab && t.focused_in_tab).map(|t| t.terminal);
        if let (Some(terminal), Some(s)) = (focused, focused.and_then(running_in)) {
            self.follow
                .insert(tab, Follow { session_id: s.session_id.clone(), from: terminal, focused_runs_it: true });
            return;
        }
        // The focused Terminal runs no Claude: keep the last session, and
        // jump if the Terminal it came from has since started another.
        let Some(f) = self.follow.get_mut(&tab) else { return };
        f.focused_runs_it = false;
        if let Some(s) = running_in(f.from) {
            f.session_id = s.session_id.clone();
        }
    }

    fn prune_ended(&mut self) {
        let mut ended: Vec<(i64, String)> = self
            .cards
            .values()
            .filter_map(|c| c.ended_at_ms.map(|at| (at, c.session_id.clone())))
            .collect();
        if ended.len() > ENDED_KEPT {
            ended.sort();
            for (_, id) in &ended[..ended.len() - ENDED_KEPT] {
                self.cards.remove(id);
                self.archive_asked.remove(id);
            }
        }
    }

    /// Of the pinned ids a pane shows, those with no card yet and not asked
    /// for before: the caller loads each from the Session archive (off the UI
    /// thread) and answers with `archive_loaded`. Each id is returned once.
    pub fn archive_wanted<'a>(&mut self, pinned: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let mut want = Vec::new();
        for id in pinned {
            if !self.cards.contains_key(id) && self.archive_asked.insert(id.to_string()) {
                want.push(id.to_string());
            }
        }
        want
    }

    /// The archive's answer for `session_id`. Keeps an ended card; a card
    /// seen live meanwhile wins. Returns whether a pane shows something new.
    pub fn archive_loaded(&mut self, session_id: &str, row: Option<&ClaudeSession>, now_ms: i64) -> bool {
        let Some(row) = row else { return false };
        if self.cards.contains_key(session_id) {
            return false;
        }
        self.cards.insert(session_id.to_string(), Card::from_archive(row, now_ms));
        self.generation += 1;
        true
    }

    /// The tab's following pane's content.
    pub fn following(&self, tab: TabRef) -> FollowingView {
        let Some(f) = self.follow.get(&tab) else { return FollowingView::NoSession };
        let Some(card) = self.cards.get(&f.session_id).cloned() else { return FollowingView::NoSession };
        let last_from = (!f.focused_runs_it || !card.is_live()).then_some(f.from);
        FollowingView::Session { card, last_from }
    }

    /// Records a session's first prompt (read from its Transcript) so its
    /// card can use it as a name. True if the card changed.
    pub fn set_first_prompt(&mut self, session_id: &str, prompt: &str) -> bool {
        let Some(card) = self.cards.get_mut(session_id) else { return false };
        if card.first_prompt.as_deref() == Some(prompt) {
            return false;
        }
        card.first_prompt = Some(prompt.to_string());
        self.generation += 1;
        true
    }

    /// The last-known card of a session, live or ended.
    pub fn card(&self, session_id: &str) -> Option<&Card> {
        self.cards.get(session_id)
    }

    /// Changes whenever something a pane shows changed.
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

/// One live session in a picker (the pin picker, the command palette).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickRow {
    pub session_id: String,
    /// Session name (or its folder / id while it has no name).
    pub title: String,
    /// The session's folder, shortened with `~`.
    pub folder: Option<String>,
    /// The Terminal's name, or "outside" for a session outside the app.
    pub place: String,
    /// "Working", "Idle" or "Waiting".
    pub status: String,
}

/// Live sessions as a tab sees them (ADR 0004): in its own Terminals, in
/// other tabs' Terminals, or outside the app.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PickGroups {
    pub this_tab: Vec<PickRow>,
    pub other_tabs: Vec<PickRow>,
    pub outside: Vec<PickRow>,
}

impl PickGroups {
    pub fn is_empty(&self) -> bool {
        self.this_tab.is_empty() && self.other_tabs.is_empty() && self.outside.is_empty()
    }
}

/// Groups `live` for `tab`. `terminal_name` names a Terminal by id.
pub fn pick_groups(
    live: &[LiveSession],
    tab: TabRef,
    terminal_name: impl Fn(TerminalRef) -> String,
    home: Option<&str>,
) -> PickGroups {
    use super::watcher::SessionClass;
    let mut groups = PickGroups::default();
    for s in live {
        let card = Card::from_live(s);
        let (list, place) = match s.class_for(&tab) {
            SessionClass::ThisTab(t) => (&mut groups.this_tab, terminal_name(t)),
            SessionClass::OtherTab(p) => (&mut groups.other_tabs, terminal_name(p.terminal)),
            SessionClass::Outside => (&mut groups.outside, "outside".to_string()),
        };
        list.push(PickRow {
            session_id: s.session_id.clone(),
            title: card.title(home),
            folder: s.cwd.as_deref().filter(|c| !c.is_empty()).map(|c| shorten_home(c, home)),
            place,
            status: card.status_word().to_string(),
        });
    }
    for list in [&mut groups.this_tab, &mut groups.other_tabs, &mut groups.outside] {
        list.sort_by(|a, b| a.title.cmp(&b.title).then_with(|| a.session_id.cmp(&b.session_id)));
    }
    groups
}

/// What `panel_view` needs to draw Claude panes.
#[derive(Clone, Copy)]
pub struct Feed<'a> {
    pub live: &'a [LiveSession],
    pub panes: &'a ClaudePanes,
    pub now_ms: i64,
    pub home: Option<&'a str>,
    /// Transcript rows held for the sessions panes show.
    pub transcripts: &'a super::held::Transcripts,
    pub gauges: &'a crate::claude::gauge_store::GaugeStore,
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn tab(n: u128) -> TabRef {
        Uuid::from_u128(n)
    }

    fn fg(tab: TabRef, terminal: u64, pid: Option<i32>, focused: bool) -> TerminalFg {
        TerminalFg { tab, terminal, foreground_pid: pid, focused_in_tab: focused }
    }

    fn session(id: &str, pid: i32, place: Option<(TabRef, u64)>) -> LiveSession {
        LiveSession {
            pid,
            session_id: id.to_string(),
            cwd: Some("/work/api".into()),
            status: Some(Status::Idle),
            status_updated_at: None,
            kind: None,
            name: Some(format!("name-{id}")),
            transcript: None,
            terminal: place.map(|(tab, terminal)| TerminalPlace { tab, terminal }),
        }
    }

    fn shown(p: &ClaudePanes, t: TabRef) -> Option<String> {
        match p.following(t) {
            FollowingView::Session { card, .. } => Some(card.session_id),
            FollowingView::NoSession => None,
        }
    }

    fn archived(id: &str) -> ClaudeSession {
        ClaudeSession {
            session_id: id.into(),
            cwd: Some("/work/api".into()),
            title: Some("Fix login".into()),
            first_prompt: Some("please fix\nmore".into()),
            started_at: Some("2026-12-01T10:00:00.000Z".into()),
            ended_at: Some("2026-12-01T11:05:00.000Z".into()),
            ..Default::default()
        }
    }

    #[test]
    fn an_unknown_pinned_id_is_asked_for_once_and_becomes_an_ended_card() {
        let mut p = ClaudePanes::default();
        assert_eq!(p.archive_wanted(["a", "a", "b"]), vec!["a".to_string(), "b".to_string()]);
        assert!(p.archive_wanted(["a"]).is_empty(), "never asked twice");
        assert!(p.archive_loaded("a", Some(&archived("a")), 5));
        let c = p.card("a").unwrap();
        assert!(c.is_frozen());
        assert_eq!(c.title(None), "Fix login");
        assert_eq!(c.ended_at_ms, Some(1_796_123_100_000));
        assert!(!p.archive_loaded("b", None, 5), "not in the archive: nothing to show");
        assert!(p.card("b").is_none());
    }

    #[test]
    fn a_session_seen_live_is_not_asked_for_nor_overwritten() {
        let mut p = ClaudePanes::default();
        p.sync(&[], &[session("s1", 10, None)], 0);
        assert!(p.archive_wanted(["s1"]).is_empty());
        assert!(!p.archive_loaded("s1", Some(&archived("s1")), 5));
        assert!(p.card("s1").unwrap().is_live());
    }

    #[test]
    fn an_archive_card_without_a_name_uses_the_first_prompt_then_the_folder() {
        let mut row = archived("a");
        row.title = None;
        assert_eq!(Card::from_archive(&row, 0).title(None), "please fix");
        row.first_prompt = None;
        assert_eq!(Card::from_archive(&row, 0).title(None), "/work/api");
        row.ended_at = None;
        assert_eq!(Card::from_archive(&row, 0).ended_at_ms, Some(1_796_119_200_000));
    }

    #[test]
    fn follows_the_focused_terminal_in_its_own_tab_only() {
        let (a, b) = (tab(1), tab(2));
        let live = [session("s1", 10, Some((a, 1))), session("s2", 20, Some((b, 5)))];
        let mut p = ClaudePanes::default();
        let terms = [fg(a, 1, Some(10), true), fg(a, 2, None, false), fg(b, 5, Some(20), true)];
        assert!(p.sync(&terms, &live, 0));
        assert_eq!(shown(&p, a).as_deref(), Some("s1"));
        assert_eq!(shown(&p, b).as_deref(), Some("s2"));
    }

    #[test]
    fn focusing_another_claude_terminal_in_the_tab_switches() {
        let a = tab(1);
        let live = [session("s1", 10, Some((a, 1))), session("s2", 20, Some((a, 2)))];
        let mut p = ClaudePanes::default();
        p.sync(&[fg(a, 1, Some(10), true), fg(a, 2, Some(20), false)], &live, 0);
        assert_eq!(shown(&p, a).as_deref(), Some("s1"));
        p.sync(&[fg(a, 1, Some(10), false), fg(a, 2, Some(20), true)], &live, 0);
        assert_eq!(shown(&p, a).as_deref(), Some("s2"));
    }

    #[test]
    fn a_session_in_another_tabs_terminal_never_switches_this_tab() {
        let (a, b) = (tab(1), tab(2));
        let live = [session("s2", 20, Some((b, 5)))];
        let mut p = ClaudePanes::default();
        p.sync(&[fg(a, 1, None, true), fg(b, 5, Some(20), true)], &live, 0);
        assert_eq!(shown(&p, a), None);
    }

    #[test]
    fn a_tab_with_no_claude_terminal_has_no_session() {
        let a = tab(1);
        let mut p = ClaudePanes::default();
        p.sync(&[fg(a, 1, None, true)], &[], 0);
        assert_eq!(p.following(a), FollowingView::NoSession);
    }

    #[test]
    fn focusing_a_non_claude_terminal_keeps_the_last_session_and_says_where_from() {
        let a = tab(1);
        let live = [session("s1", 10, Some((a, 1)))];
        let mut p = ClaudePanes::default();
        p.sync(&[fg(a, 1, Some(10), true), fg(a, 2, None, false)], &live, 0);
        assert!(matches!(p.following(a), FollowingView::Session { last_from: None, .. }));
        p.sync(&[fg(a, 1, Some(10), false), fg(a, 2, None, true)], &live, 0);
        match p.following(a) {
            FollowingView::Session { card, last_from } => {
                assert_eq!(card.session_id, "s1");
                assert_eq!(last_from, Some(1));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn clear_in_the_followed_terminal_jumps_to_the_new_session() {
        let a = tab(1);
        let terms = [fg(a, 1, Some(10), true)];
        let mut p = ClaudePanes::default();
        p.sync(&terms, &[session("s1", 10, Some((a, 1)))], 0);
        // /clear: the same process now runs another session id.
        p.sync(&terms, &[session("s2", 10, Some((a, 1)))], 5);
        assert_eq!(shown(&p, a).as_deref(), Some("s2"));
        // A Subagent drill-in is keyed by the session id it was opened on, so
        // it no longer matches and the pane is back on the main view.
        assert_eq!(p.card("s1").map(|c| c.is_frozen()), Some(true));
    }

    #[test]
    fn the_pane_jumps_even_while_another_terminal_has_focus() {
        let a = tab(1);
        let mut p = ClaudePanes::default();
        let before = [fg(a, 1, Some(10), true), fg(a, 2, None, false)];
        p.sync(&before, &[session("s1", 10, Some((a, 1)))], 0);
        let after = [fg(a, 1, Some(10), false), fg(a, 2, None, true)];
        p.sync(&after, &[session("s2", 10, Some((a, 1)))], 5);
        assert_eq!(shown(&p, a).as_deref(), Some("s2"));
    }

    #[test]
    fn an_ended_session_keeps_its_card_frozen_with_the_end_time() {
        let a = tab(1);
        let terms = [fg(a, 1, Some(10), true)];
        let mut p = ClaudePanes::default();
        p.sync(&terms, &[session("s1", 10, Some((a, 1)))], 1_000);
        p.sync(&terms, &[], 2_000);
        let card = p.card("s1").expect("kept after it ended");
        assert!(card.is_frozen());
        assert_eq!(card.ended_at_ms, Some(2_000));
        assert!(card.status_text(9_000).starts_with("Ended"));
        // Time passing doesn't move the end time.
        p.sync(&terms, &[], 9_000);
        assert_eq!(p.card("s1").and_then(|c| c.ended_at_ms), Some(2_000));
    }

    #[test]
    fn the_picker_groups_sessions_by_where_they_run() {
        let (a, b) = (tab(1), tab(2));
        let mut busy = session("s3", 30, None);
        busy.status = Some(Status::Busy);
        let live = [session("s1", 10, Some((a, 1))), session("s2", 20, Some((b, 5))), busy];
        let g = pick_groups(&live, a, |t| format!("T{t}"), Some("/work"));
        assert_eq!(g.this_tab.len(), 1);
        assert_eq!((g.this_tab[0].place.as_str(), g.this_tab[0].title.as_str()), ("T1", "name-s1"));
        assert_eq!(g.this_tab[0].folder.as_deref(), Some("~/api"));
        assert_eq!(g.other_tabs[0].place, "T5");
        assert_eq!((g.outside[0].place.as_str(), g.outside[0].status.as_str()), ("outside", "Working"));
        assert!(!g.is_empty() && PickGroups::default().is_empty());
    }

    #[test]
    fn sync_reports_no_change_when_nothing_changed() {
        let a = tab(1);
        let live = [session("s1", 10, Some((a, 1)))];
        let terms = [fg(a, 1, Some(10), true)];
        let mut p = ClaudePanes::default();
        assert!(p.sync(&terms, &live, 0));
        assert!(!p.sync(&terms, &live, 5));
    }

    #[test]
    fn header_text() {
        let mut c = Card::from_live(&session("s1", 10, None));
        assert_eq!(c.title(None), "name-s1");
        c.name = None;
        assert_eq!(c.title(Some("/work")), "~/api");
        c.cwd = None;
        assert_eq!(c.title(None), "s1");
        c.status = Some(Status::Busy);
        c.status_updated_at = Some(1_000);
        assert_eq!(c.status_text(1_000 + 760_000), "Working · 12m 40s");
        c.status = Some(Status::Waiting);
        assert_eq!(c.status_text(0), "Waiting");
        c.status = Some(Status::Idle);
        assert_eq!(c.status_text(0), "Idle");
        assert_eq!(elapsed(5), "5s");
        assert_eq!(elapsed(3900), "1h 05m");
    }
}
