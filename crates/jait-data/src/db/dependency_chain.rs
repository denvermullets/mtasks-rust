//! The Dependency map as a vertical chain (ADR 0020, JRAN-86). The levels come
//! from desktop's `jait_core::dep_graph::issue_graph`; this only lays them out
//! top to bottom with a "blocks X" / "after Y" line per row. Pure over a
//! `rusqlite::Connection`.

use std::collections::{BTreeMap, HashMap};

use rusqlite::{params, Connection, Result};

use super::queries;
use jait_core::dep_graph::{self, IssueGraph};
use jait_core::models::{Issue, Priority};

pub const MIN_DEPTH: usize = 1;
pub const MAX_DEPTH: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainRow {
    /// Local issue id.
    pub id: String,
    /// "COR-12"; just the team key for an issue with no number yet.
    pub key: String,
    pub title: String,
    pub lane_name: String,
    pub priority_value: i32,
    pub priority_label: String,
    /// "blocks COR-2, COR-3" (a blocker level) or "after COR-1" (a blocked
    /// level); `None` on the focus and on related rows.
    pub line: Option<String>,
    /// The issues the line names, in the same order.
    pub line_issue_ids: Vec<String>,
}

/// One level of the chain, 1 = adjacent to the focus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainLevel {
    pub depth: usize,
    pub rows: Vec<ChainRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelatedKind {
    Relates,
    /// The focus duplicates the other issue.
    Duplicates,
    /// The other issue duplicates the focus.
    DuplicatedBy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainRelated {
    pub kind: RelatedKind,
    pub row: ChainRow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyChain {
    /// The depth used, after clamping to 1..=5.
    pub depth: usize,
    /// Blockers, farthest level first so the nearest is last.
    pub upstream: Vec<ChainLevel>,
    pub focus: ChainRow,
    pub related: Vec<ChainRelated>,
    /// Blocked issues, nearest level first.
    pub downstream: Vec<ChainLevel>,
    /// The chain goes deeper than `depth`.
    pub more_beyond_depth: bool,
}

/// The chain around `issue_id`, or `None` if there is no such live issue.
pub fn dependency_chain(conn: &Connection, issue_id: &str, depth: usize) -> Result<Option<DependencyChain>> {
    let depth = depth.clamp(MIN_DEPTH, MAX_DEPTH);
    let Some(focus) = queries::get_issue(conn, issue_id)? else {
        return Ok(None);
    };
    let issues = queries::issues_for_team(conn, &focus.team_id)?;
    let lanes = queries::lanes_for_team(conn, &focus.team_id)?;
    let deps = queries::all_issue_dependencies(conn)?;
    let Some(graph) = dep_graph::issue_graph(issue_id, &deps, &issues, &lanes, depth) else {
        return Ok(None);
    };
    let team_key: String = conn
        .query_row("SELECT identifier FROM teams WHERE id = ?1", params![focus.team_id], |r| r.get(0))
        .unwrap_or_default();
    let lane_names: HashMap<&str, &str> = lanes.iter().map(|l| (l.id.as_str(), l.name.as_str())).collect();
    Ok(Some(layout(&graph, depth, &team_key, &lane_names)))
}

fn layout(
    graph: &IssueGraph,
    depth: usize,
    team_key: &str,
    lane_names: &HashMap<&str, &str>,
) -> DependencyChain {
    let key_of = |i: &Issue| match i.team_number {
        Some(n) => format!("{team_key}-{n}"),
        None => team_key.to_string(),
    };
    let row = |i: &Issue, line: Option<(&str, Vec<&Issue>)>| {
        let p = Priority::from_i32(i.priority);
        ChainRow {
            id: i.id.clone(),
            key: key_of(i),
            title: i.title.clone(),
            lane_name: lane_names.get(i.lane_id.as_str()).copied().unwrap_or_default().to_string(),
            priority_value: i.priority,
            priority_label: p.label().to_string(),
            line: line.as_ref().filter(|(_, v)| !v.is_empty()).map(|(verb, v)| {
                format!("{verb} {}", v.iter().map(|x| key_of(x)).collect::<Vec<_>>().join(", "))
            }),
            line_issue_ids: line.map(|(_, v)| v.iter().map(|x| x.id.clone()).collect()).unwrap_or_default(),
        }
    };

    let by_id: HashMap<&str, &Issue> = graph
        .upstream
        .values()
        .chain(graph.downstream.values())
        .flatten()
        .chain(std::iter::once(&graph.focus))
        .map(|i| (i.id.as_str(), i))
        .collect();
    // Distance from the focus on its own side (focus = 0). A row's line names
    // only issues strictly nearer the focus, so it reads as one step of the chain.
    fn dist<'a>(side: &'a BTreeMap<usize, Vec<Issue>>, focus: &'a Issue) -> HashMap<&'a str, usize> {
        side.iter()
            .flat_map(|(d, v)| v.iter().map(move |i| (i.id.as_str(), *d)))
            .chain([(focus.id.as_str(), 0)])
            .collect()
    }
    let up_dist = dist(&graph.upstream, &graph.focus);
    let down_dist = dist(&graph.downstream, &graph.focus);
    // `blocks` edges inside the chain, in the order the graph reported them.
    let block_edges: Vec<(&str, &str)> = graph
        .edges
        .iter()
        .filter(|e| e.kind == "blocks")
        .map(|e| (e.from.as_str(), e.to.as_str()))
        .collect();

    let upstream = graph
        .upstream
        .iter()
        .rev()
        .map(|(d, issues)| ChainLevel {
            depth: *d,
            rows: issues
                .iter()
                .map(|i| {
                    let mut targets: Vec<&Issue> = block_edges
                        .iter()
                        .filter(|(from, to)| *from == i.id && up_dist.get(to).is_some_and(|t| *t < *d))
                        .filter_map(|(_, to)| by_id.get(to).copied())
                        .collect();
                    sort_by_number(&mut targets);
                    row(i, Some(("blocks", targets)))
                })
                .collect(),
        })
        .collect();
    let downstream = graph
        .downstream
        .iter()
        .map(|(d, issues)| ChainLevel {
            depth: *d,
            rows: issues
                .iter()
                .map(|i| {
                    let mut sources: Vec<&Issue> = block_edges
                        .iter()
                        .filter(|(from, to)| *to == i.id && down_dist.get(from).is_some_and(|t| *t < *d))
                        .filter_map(|(from, _)| by_id.get(from).copied())
                        .collect();
                    sort_by_number(&mut sources);
                    row(i, Some(("after", sources)))
                })
                .collect(),
        })
        .collect();
    let related = graph
        .related
        .iter()
        .map(|r| ChainRelated {
            kind: match r.direction.as_str() {
                "duplicates" => RelatedKind::Duplicates,
                "duplicated_by" => RelatedKind::DuplicatedBy,
                _ => RelatedKind::Relates,
            },
            row: row(&r.issue, None),
        })
        .collect();

    DependencyChain {
        depth,
        upstream,
        focus: row(&graph.focus, None),
        related,
        downstream,
        more_beyond_depth: graph.truncated,
    }
}

fn sort_by_number(issues: &mut Vec<&Issue>) {
    issues.sort_by_key(|i| (i.team_number, i.id.clone()));
    issues.dedup_by_key(|i| i.id.clone());
}
