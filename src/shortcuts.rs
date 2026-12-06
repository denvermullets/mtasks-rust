//! The inventory of keyboard shortcuts: the Shortcuts page lists it, and the
//! bottom bar's hint text lives here too so the two stay together.

/// One shortcut: the keys and what they do.
pub struct Shortcut {
    pub keys: &'static str,
    pub does: &'static str,
}

/// A context's shortcuts, under its heading.
pub struct Group {
    pub title: &'static str,
    pub shortcuts: &'static [Shortcut],
}

const fn s(keys: &'static str, does: &'static str) -> Shortcut {
    Shortcut { keys, does }
}

/// Every shortcut, grouped by where it works.
pub const GROUPS: &[Group] = &[
    Group {
        title: "Global",
        shortcuts: &[
            s("\u{2318}K", "Command palette (\u{2318}T there: open the result in a new Tab)"),
            s("\u{2318}\u{21e7}F", "Search"),
            s("\u{2318}B", "Toggle the sidebar"),
            s("\u{2318}T", "New Tab"),
            s("\u{2318}\u{21e7}T", "Reopen the last closed Tab"),
            s("\u{2318}W", "Close the Tab"),
            s("\u{2318}\u{2325}\u{2190} \u{2192}", "Switch Tab (also \u{2318}[ and \u{2318}])"),
            s("\u{2318}1-9", "Go to the Nth Tab"),
            s("S", "Sync now"),
            s("P", "New project"),
            s("L", "Labels page"),
            s("I", "Inbox"),
            s(",", "Settings"),
            s("?", "This page"),
            s("Esc", "Close the open dialog"),
        ],
    },
    Group {
        title: "Board and list",
        shortcuts: &[
            s("\u{2191} \u{2193} \u{2190} \u{2192}", "Move focus"),
            s("Enter", "Open the focused issue"),
            s("c / n", "Create an issue"),
            s("e", "Edit the focused issue"),
            s("s", "Status"),
            s("p", "Priority"),
            s("l", "Labels"),
            s("j", "Project"),
            s("m", "Move to the next lane"),
            s("M", "Move to the previous lane"),
            s("t", "Move to another team"),
            s("D", "Delete"),
            s("v", "Switch between board and list"),
            s("C", "Collapse or expand the section"),
            s("1-4", "Set the priority"),
        ],
    },
    Group {
        title: "Issue detail",
        shortcuts: &[
            s("s", "Status"),
            s("p", "Priority"),
            s("l", "Labels"),
            s("j", "Project"),
            s("a", "Attach a file"),
            s("e", "Edit the description"),
            s("/", "Show or hide properties"),
        ],
    },
    Group {
        title: "Project detail",
        shortcuts: &[s("e", "Edit the description"), s("/", "Show or hide properties")],
    },
    Group {
        title: "Inbox",
        shortcuts: &[
            s("j / k", "Move"),
            s("f", "Unread or all"),
            s("Enter", "Open"),
            s("r", "Mark read"),
            s("R", "Mark all read"),
        ],
    },
    Group {
        title: "Pickers",
        shortcuts: &[s("\u{2191} \u{2193}", "Move"), s("Enter", "Pick"), s("Esc", "Close")],
    },
    Group {
        title: "Terminals",
        shortcuts: &[
            s("\u{2318}J", "Focus the Terminal panel, or give the keyboard back"),
            s("\u{2318}\u{21e7}J", "Hide the Terminal panel"),
            s("\u{2318}P", "Go to the next Terminal that Needs you"),
        ],
    },
];

/// The hint on the left of the bottom bar.
pub fn bar_hint(in_inbox: bool, on_project: bool) -> &'static str {
    if in_inbox {
        "[j/k] move  [f] unread/all  [Enter] open  [r] read  [R] read all  [?]help"
    } else if on_project {
        "[e]dit description [/]properties [S]ync [?]help"
    } else {
        "[c]reate [e]dit [s]tatus [p]riority [l]abels [j] project [D]elete [v]iew [S]ync [?]help"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has(keys: &str, does_part: &str) -> bool {
        GROUPS.iter().flat_map(|g| g.shortcuts).any(|s| s.keys == keys && s.does.contains(does_part))
    }

    #[test]
    fn lists_cmd_p_for_the_next_terminal_that_needs_you_and_the_project_properties_key() {
        assert!(has("\u{2318}P", "next Terminal that Needs you"));
        assert!(has("/", "properties"));
    }

    #[test]
    fn every_group_has_shortcuts_and_none_is_blank() {
        assert!(GROUPS.len() >= 7);
        for g in GROUPS {
            assert!(!g.shortcuts.is_empty(), "{} is empty", g.title);
            for sc in g.shortcuts {
                assert!(!sc.keys.is_empty() && !sc.does.is_empty());
            }
        }
    }
}
