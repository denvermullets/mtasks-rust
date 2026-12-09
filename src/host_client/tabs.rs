//! JRST-828: the app's Tab list as the Host wants it (`set_tabs`). Plain: no
//! Iced types, no database, no clock. The app builds the list after each
//! message (only while the Host link is up) and sends it only when it differs
//! from what the Host was last told, so a burst of Tab changes inside one
//! message is one update and an idle app sends nothing.

use jait_proto::control::TabInfo;

/// What the app knows about one open Tab.
pub struct TabFacts<'a> {
    pub id: String,
    /// The Tab's bar label.
    pub name: &'a str,
    /// The team the Tab is on; `None` on a cross-team page.
    pub team: Option<&'a str>,
    /// The project the Tab's page is on, if any.
    pub project: Option<&'a str>,
    /// The folder a Terminal started in this Tab begins in (the project's,
    /// else the team's); `None` when neither is set.
    pub cwd: Option<String>,
}

/// The Tab list for `set_tabs`, in bar order. An empty team or project is
/// none (the Host's start label has no empty parts).
pub fn build<'a>(tabs: impl IntoIterator<Item = TabFacts<'a>>) -> Vec<TabInfo> {
    let some = |s: Option<&str>| s.filter(|s| !s.is_empty()).map(str::to_string);
    tabs.into_iter()
        .map(|t| TabInfo { id: t.id, name: t.name.to_string(), team: some(t.team), project: some(t.project), cwd: t.cwd.filter(|c| !c.is_empty()) })
        .collect()
}

/// What the Host was last told on this connection.
#[derive(Debug, Default)]
pub struct TabSync {
    sent: Option<Vec<TabInfo>>,
}

impl TabSync {
    /// The list to send now, or `None` when there is nothing to do: the link
    /// is down (the next connect sends again), or the Host already has it.
    /// `current` is only called when the link is up.
    pub fn next(&mut self, up: bool, current: impl FnOnce() -> Vec<TabInfo>) -> Option<Vec<TabInfo>> {
        if !up {
            self.sent = None;
            return None;
        }
        let tabs = current();
        if self.sent.as_ref() == Some(&tabs) {
            return None;
        }
        self.sent = Some(tabs.clone());
        Some(tabs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts<'a>(id: &str, name: &'a str, team: Option<&'a str>, project: Option<&'a str>) -> TabFacts<'a> {
        TabFacts { id: id.into(), name, team, project, cwd: None }
    }

    fn list(names: &[&str]) -> Vec<TabInfo> {
        build(names.iter().enumerate().map(|(i, n)| facts(&i.to_string(), n, Some("t"), None)))
    }

    #[test]
    fn builds_in_order_with_empty_parts_as_none() {
        let tabs = build([facts("a", "PROJ", Some("t1"), Some("p1")), facts("b", "Inbox", Some(""), None)]);
        assert_eq!(tabs[0], TabInfo { id: "a".into(), name: "PROJ".into(), team: Some("t1".into()), project: Some("p1".into()), cwd: None });
        assert_eq!(tabs[1], TabInfo { id: "b".into(), name: "Inbox".into(), team: None, project: None, cwd: None });
    }

    #[test]
    fn cwd_is_carried_and_empty_is_none() {
        let with = |cwd: Option<&str>| TabFacts { cwd: cwd.map(str::to_string), ..facts("a", "A", Some("t"), None) };
        let tabs = build([with(Some("/work")), with(None), with(Some(""))]);
        assert_eq!(tabs.iter().map(|t| t.cwd.clone()).collect::<Vec<_>>(), vec![Some("/work".to_string()), None, None]);
        // a folder change alone resends
        let mut s = TabSync::default();
        assert!(s.next(true, || build([with(None)])).is_some());
        assert!(s.next(true, || build([with(Some("/work"))])).is_some());
        assert_eq!(s.next(true, || build([with(Some("/work"))])), None);
    }

    #[test]
    fn sends_once_on_connect_then_only_changes() {
        let mut s = TabSync::default();
        assert_eq!(s.next(true, || list(&["a"])), Some(list(&["a"])));
        assert_eq!(s.next(true, || list(&["a"])), None);
        // open, rename, close, move each change the list
        assert!(s.next(true, || list(&["a", "b"])).is_some());
        assert!(s.next(true, || list(&["a", "c"])).is_some());
        assert!(s.next(true, || vec![]).is_some());
        let moved = build([facts("0", "a", Some("t"), Some("p"))]);
        assert!(s.next(true, || list(&["a"])).is_some());
        assert!(s.next(true, || moved.clone()).is_some());
        assert_eq!(s.next(true, || moved.clone()), None);
    }

    #[test]
    fn down_builds_nothing_and_reconnect_resends() {
        let mut s = TabSync::default();
        s.next(true, || list(&["a"]));
        assert_eq!(s.next(false, || panic!("not built while down")), None);
        assert_eq!(s.next(true, || list(&["a"])), Some(list(&["a"])));
    }
}
