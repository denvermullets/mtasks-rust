//! The Hierarchy outline for the phone (JRAN-88, ADR 0020): the whole Sub-issue
//! tree an issue sits in, from its top-level issue, as screen-ready rows. The
//! tree walk, default collapsing and flip rules are desktop's own
//! (`jait_core::hierarchy`), so rows and done/total counts match desktop's.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension, Result};

use super::queries;
use jait_core::hierarchy::{outline_rows, Hierarchy, MAX_DEPTH};
use jait_core::models::Lane;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineItem {
    pub id: String,
    /// "COR-12".
    pub key: String,
    pub title: String,
    pub lane_name: String,
    pub lane_color: Option<String>,
    /// The Lane's workflow category (backlog, unstarted, started, completed, canceled).
    pub lane_category: Option<String>,
    /// Completed or canceled lane: shown dimmed, counted as done.
    pub closed: bool,
    pub assignee: Option<String>,
    /// 0 for the top-level issue.
    pub depth: usize,
    pub has_children: bool,
    /// Children are showing in the list below this row.
    pub expanded: bool,
    /// Closed direct Sub-issues, for parents.
    pub done: Option<usize>,
    pub total: Option<usize>,
    /// The issue the page is centred on.
    pub is_focus: bool,
    /// On the path from the top-level issue down to the focus (the focus included).
    pub on_path: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HierarchyOutline {
    pub focus_id: String,
    /// Only the rows showing, top to bottom. Empty when the focus has neither
    /// a parent nor Sub-issues.
    pub rows: Vec<OutlineItem>,
    /// The tree is deeper than [`MAX_DEPTH`] levels.
    pub truncated: bool,
}

/// `flipped`: ids the user toggled away from their default open/closed state.
pub fn hierarchy_outline(
    conn: &Connection,
    issue_id: &str,
    flipped: &HashSet<String>,
) -> Result<Option<HierarchyOutline>> {
    let Some(focus) = queries::get_issue(conn, issue_id)? else {
        return Ok(None);
    };
    let issues = queries::issues_for_team(conn, &focus.team_id)?;
    let lanes = queries::lanes_for_team(conn, &focus.team_id)?;
    let hierarchy = Hierarchy::new(&issues, &lanes);
    let Some(tree) = hierarchy.tree(issue_id, MAX_DEPTH) else {
        return Ok(None);
    };
    let outline = |rows| HierarchyOutline { focus_id: issue_id.to_string(), rows, truncated: tree.truncated };
    if tree.ancestors.is_empty() && tree.children_of(issue_id).is_empty() {
        return Ok(Some(outline(Vec::new())));
    }

    let team_key: String = conn
        .query_row("SELECT identifier FROM teams WHERE id = ?1", params![focus.team_id], |r| r.get(0))
        .optional()?
        .unwrap_or_default();
    let by_id: HashMap<&str, &jait_core::models::Issue> = issues.iter().map(|i| (i.id.as_str(), i)).collect();
    let lane_of = |lane_id: &str| -> Option<&Lane> { lanes.iter().find(|l| l.id == lane_id) };
    let closed = |i: &jait_core::models::Issue| {
        lane_of(&i.lane_id)
            .and_then(|l| l.category.as_deref())
            .is_some_and(|c| matches!(c, "completed" | "canceled"))
    };
    let path: HashSet<&str> = tree.ancestors.iter().map(String::as_str).chain([issue_id]).collect();

    let mut rows = Vec::new();
    for r in outline_rows(&tree, issue_id, flipped) {
        let Some(node) = by_id.get(r.id.as_str()) else { continue };
        let kids: Vec<_> = tree.children_of(&r.id).iter().filter_map(|c| by_id.get(c.as_str())).collect();
        let lane = lane_of(&node.lane_id);
        let assignee = match &node.assignee_id {
            Some(id) => conn
                .query_row("SELECT name FROM members WHERE id = ?1", params![id], |r| r.get(0))
                .optional()?,
            None => None,
        };
        rows.push(OutlineItem {
            id: node.id.clone(),
            key: match node.team_number {
                Some(n) => format!("{team_key}-{n}"),
                None => team_key.clone(),
            },
            title: node.title.clone(),
            lane_name: lane.map(|l| l.name.clone()).unwrap_or_default(),
            lane_color: lane.and_then(|l| l.color.clone()),
            lane_category: lane.and_then(|l| l.category.clone()),
            closed: closed(node),
            assignee,
            depth: r.depth,
            has_children: r.has_children,
            expanded: r.expanded,
            done: (!kids.is_empty()).then(|| kids.iter().filter(|k| closed(k)).count()),
            total: (!kids.is_empty()).then_some(kids.len()),
            is_focus: node.id == issue_id,
            on_path: path.contains(node.id.as_str()),
        });
    }
    Ok(Some(outline(rows)))
}
