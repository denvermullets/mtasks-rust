//! The Project dependency map as rank sections (ADR 0020, JRAN-104). The ranks come
//! from desktop's `jait_core::dep_graph::project_graph` (its columns, left to right);
//! this only lays them out top to bottom with an "after X, Y" line per row after
//! Rank 1. Pure over a `rusqlite::Connection`.

use std::collections::HashMap;

use rusqlite::{params, Connection, Result};

use super::queries;
use jait_core::dep_graph::{self, ProjectGraph};
use jait_core::models::{Issue, Priority};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankRow {
    /// Local issue id.
    pub id: String,
    /// "COR-12"; just the team key for an issue with no number yet.
    pub key: String,
    pub title: String,
    pub lane_name: String,
    pub priority_value: i32,
    pub priority_label: String,
    /// "after COR-1, COR-2" on rows after Rank 1 that have blockers; else `None`.
    pub line: Option<String>,
    /// The issues the line names, in the same order.
    pub line_issue_ids: Vec<String>,
    /// Their project's name ("No project" if none), only for issues outside the project.
    pub outside_project: Option<String>,
}

/// One rank, 1 = "start here".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankSection {
    pub rank: usize,
    pub rows: Vec<RankRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectDependencyMap {
    pub project_name: String,
    pub active_only: bool,
    pub ranks: Vec<RankSection>,
}

/// The map for `project_id`, or `None` if there is no such project.
pub fn project_dependency_map(
    conn: &Connection,
    project_id: &str,
    active_only: bool,
) -> Result<Option<ProjectDependencyMap>> {
    let Some(project) = queries::get_project(conn, project_id)? else {
        return Ok(None);
    };
    let issues = queries::issues_for_team(conn, &project.team_id)?;
    let lanes = queries::lanes_for_team(conn, &project.team_id)?;
    let projects = queries::projects_for_team(conn, &project.team_id)?;
    let deps = queries::all_issue_dependencies(conn)?;
    let graph = dep_graph::project_graph(&project, &deps, &issues, &lanes, &projects, active_only);
    let team_key: String = conn
        .query_row("SELECT identifier FROM teams WHERE id = ?1", params![project.team_id], |r| r.get(0))
        .unwrap_or_default();
    let lane_names: HashMap<&str, &str> = lanes.iter().map(|l| (l.id.as_str(), l.name.as_str())).collect();
    Ok(Some(ProjectDependencyMap {
        project_name: project.name.clone(),
        active_only,
        ranks: layout(&graph, &team_key, &lane_names),
    }))
}

fn layout(graph: &ProjectGraph, team_key: &str, lane_names: &HashMap<&str, &str>) -> Vec<RankSection> {
    let key_of = |i: &Issue| match i.team_number {
        Some(n) => format!("{team_key}-{n}"),
        None => team_key.to_string(),
    };
    let rank_of: HashMap<&str, usize> = graph
        .columns
        .iter()
        .enumerate()
        .flat_map(|(r, c)| c.iter().map(move |n| (n.issue.id.as_str(), r)))
        .collect();
    let by_id: HashMap<&str, &Issue> =
        graph.columns.iter().flatten().map(|n| (n.issue.id.as_str(), &n.issue)).collect();

    graph
        .columns
        .iter()
        .enumerate()
        .map(|(r, column)| RankSection {
            rank: r + 1,
            rows: column
                .iter()
                .map(|n| {
                    let i = &n.issue;
                    // Blockers strictly earlier, so the line reads as "after" even around a cycle.
                    let mut blockers: Vec<&Issue> = if r == 0 {
                        Vec::new()
                    } else {
                        graph
                            .edges
                            .iter()
                            .filter(|e| e.kind == "blocks" && e.to == i.id)
                            .filter(|e| rank_of.get(e.from.as_str()).is_some_and(|fr| *fr < r))
                            .filter_map(|e| by_id.get(e.from.as_str()).copied())
                            .collect()
                    };
                    blockers.sort_by_key(|b| (b.team_number, b.id.clone()));
                    blockers.dedup_by_key(|b| b.id.clone());
                    let p = Priority::from_i32(i.priority);
                    RankRow {
                        id: i.id.clone(),
                        key: key_of(i),
                        title: i.title.clone(),
                        lane_name: lane_names.get(i.lane_id.as_str()).copied().unwrap_or_default().to_string(),
                        priority_value: i.priority,
                        priority_label: p.label().to_string(),
                        line: (!blockers.is_empty()).then(|| {
                            format!("after {}", blockers.iter().map(|b| key_of(b)).collect::<Vec<_>>().join(", "))
                        }),
                        line_issue_ids: blockers.iter().map(|b| b.id.clone()).collect(),
                        outside_project: n.outside_project.clone(),
                    }
                })
                .collect(),
        })
        .collect()
}
