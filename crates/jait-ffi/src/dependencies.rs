//! The Dependency map query (JRAN-86, ADR 0020): an issue's chain as screen-ready
//! levels. The graph is desktop's `dep_graph::issue_graph`; the layout is in
//! `jait_data::db::dependency_chain`.

use jait_data::db::dependency_chain as chain;

use crate::{CoreError, JaitCore};

/// One issue row in the chain.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChainRow {
    /// Local issue id (what change events and commands use).
    pub id: String,
    /// "COR-12".
    pub key: String,
    pub title: String,
    pub lane_name: String,
    /// 0 urgent .. 4 no priority.
    pub priority: i32,
    pub priority_label: String,
    /// "blocks COR-2, COR-3" on a blocker row, "after COR-1" on a blocked row;
    /// null on the focus and on related rows.
    pub line: Option<String>,
    /// Local ids of the issues `line` names, in the same order.
    pub line_issue_ids: Vec<String>,
}

/// One level of the chain; depth 1 is adjacent to the focus.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChainLevel {
    pub depth: u32,
    pub rows: Vec<ChainRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RelatedKind {
    Relates,
    /// The focus duplicates the other issue.
    Duplicates,
    /// The other issue duplicates the focus.
    DuplicatedBy,
}

/// A related or duplicate issue, tagged with its kind.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChainRelated {
    pub kind: RelatedKind,
    pub row: ChainRow,
}

/// The Dependencies tab, top to bottom: `upstream` levels, `focus` (with its
/// `related` chips), then `downstream` levels.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DependencyChain {
    /// The depth used (the request clamped to 1..=5).
    pub depth: u32,
    /// Issues that block the focus, farthest level first so the nearest is last.
    pub upstream: Vec<ChainLevel>,
    pub focus: ChainRow,
    pub related: Vec<ChainRelated>,
    /// Issues the focus blocks, nearest level first.
    pub downstream: Vec<ChainLevel>,
    /// The chain goes deeper than `depth`: offer "More beyond depth N".
    pub more_beyond_depth: bool,
}

fn row(r: chain::ChainRow) -> ChainRow {
    ChainRow {
        id: r.id,
        key: r.key,
        title: r.title,
        lane_name: r.lane_name,
        priority: r.priority_value,
        priority_label: r.priority_label,
        line: r.line,
        line_issue_ids: r.line_issue_ids,
    }
}

fn levels(ls: Vec<chain::ChainLevel>) -> Vec<ChainLevel> {
    ls.into_iter()
        .map(|l| ChainLevel { depth: l.depth as u32, rows: l.rows.into_iter().map(row).collect() })
        .collect()
}

impl From<chain::DependencyChain> for DependencyChain {
    fn from(c: chain::DependencyChain) -> Self {
        Self {
            depth: c.depth as u32,
            upstream: levels(c.upstream),
            focus: row(c.focus),
            related: c
                .related
                .into_iter()
                .map(|r| ChainRelated {
                    kind: match r.kind {
                        chain::RelatedKind::Relates => RelatedKind::Relates,
                        chain::RelatedKind::Duplicates => RelatedKind::Duplicates,
                        chain::RelatedKind::DuplicatedBy => RelatedKind::DuplicatedBy,
                    },
                    row: row(r.row),
                })
                .collect(),
            downstream: levels(c.downstream),
            more_beyond_depth: c.more_beyond_depth,
        }
    }
}

#[uniffi::export]
impl JaitCore {
    /// The Dependency map chain for the local issue `issue_id`, `depth` levels
    /// each way (clamped to 1..=5); `None` when the issue does not exist. Same
    /// team as the issue only, as on desktop. Synchronous SQLite read: call it
    /// off the main thread, and re-run it on an `EntityKind.Issue` change.
    pub fn dependency_chain(&self, issue_id: String, depth: u32) -> Result<Option<DependencyChain>, CoreError> {
        let conn = self.storage().open().map_err(|e| CoreError::Storage(e.to_string()))?;
        chain::dependency_chain(&conn, &issue_id, depth as usize)
            .map(|c| c.map(DependencyChain::from))
            .map_err(|e| CoreError::Storage(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LinkKind;
    use jait_data::fake_rails::FakeRails;
    use serde_json::json;
    use std::time::{Duration, Instant};

    const N: i64 = 8;

    fn rails() -> FakeRails {
        let rails = FakeRails::start();
        rails.json("GET", "/api/v1/teams", json!([{ "id": 5, "name": "Core", "identifier": "COR", "role": "owner" }]));
        rails.json("GET", "/api/v1/teams/5/lanes", json!([{ "id": 11, "name": "Backlog", "color": "#6B7280", "position": 0 }]));
        let issues: Vec<_> = (1..=N)
            .map(|id| {
                json!({
                    "id": id, "identifier": format!("COR-{id}"), "title": format!("Issue {id}"), "priority": "medium",
                    "estimate": null, "due_date": null, "lane": { "id": 11, "name": "Backlog" },
                    "assignee": null, "creator": null, "project": null, "labels": [],
                    "parent_issue_id": null,
                    "created_at": "2026-01-01T00:00:00.000Z", "updated_at": "2026-01-01T00:00:00.000Z"
                })
            })
            .collect();
        rails.json("GET", "/api/v1/teams/5/issues", json!(issues));
        rails
    }

    /// A core holding issues COR-1..COR-8 (index 0..7), sync stopped, no links.
    fn core_with_issues(rails: &FakeRails, tag: &str) -> (std::sync::Arc<JaitCore>, Vec<String>) {
        let dir = std::env::temp_dir().join(format!("jait-ffi-deps-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let core = JaitCore::new(
            dir.join("jait.db").to_string_lossy().into(),
            dir.join("files").to_string_lossy().into(),
        )
        .unwrap();
        core.set_credentials(rails.base_url().to_string(), "tok".into()).unwrap();
        core.start_sync().unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        let count = || core.storage().open().unwrap().query_row("SELECT COUNT(*) FROM issues", [], |r| r.get::<_, i64>(0)).unwrap();
        while count() != N {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(25));
        }
        core.stop_sync();
        let conn = core.storage().open().unwrap();
        let ids = (1..=N)
            .map(|n| conn.query_row("SELECT id FROM issues WHERE remote_id = ?1", [n], |r| r.get(0)).unwrap())
            .collect();
        (core, ids)
    }

    /// `a blocks b` for 1-based issue numbers.
    fn blocks(core: &JaitCore, ids: &[String], a: usize, b: usize) {
        core.add_link(ids[a - 1].clone(), LinkKind::Blocks, ids[b - 1].clone()).unwrap();
    }

    fn keys(level: &ChainLevel) -> Vec<&str> {
        level.rows.iter().map(|r| r.key.as_str()).collect()
    }

    #[test]
    fn levels_lines_and_related_lay_out_top_to_bottom() {
        let rails = rails();
        let (core, ids) = core_with_issues(&rails, "layout");
        // 1 and 2 block 3; 3 blocks 4; 4 blocks 5; 6 blocks 1 (so 6 is two up); 5 and 4 both block 7 (7 is one level down, after COR-4 only).
        for (a, b) in [(1, 3), (2, 3), (3, 4), (4, 5), (6, 1), (5, 7), (4, 7)] {
            blocks(&core, &ids, a, b);
        }

        let c = core.dependency_chain(ids[3].clone(), 3).unwrap().unwrap(); // focus COR-4
        assert_eq!(c.depth, 3);
        assert_eq!(c.focus.key, "COR-4");
        assert_eq!(c.focus.line, None);
        // Farthest first, nearest last.
        assert_eq!(c.upstream.iter().map(|l| l.depth).collect::<Vec<_>>(), vec![3, 2, 1]);
        assert_eq!(keys(&c.upstream[0]), vec!["COR-6"]);
        assert_eq!(keys(&c.upstream[1]), vec!["COR-1", "COR-2"]);
        assert_eq!(keys(&c.upstream[2]), vec!["COR-3"]);
        assert_eq!(c.upstream[0].rows[0].line.as_deref(), Some("blocks COR-1"));
        assert_eq!(c.upstream[1].rows[0].line.as_deref(), Some("blocks COR-3"));
        assert_eq!(c.upstream[2].rows[0].line.as_deref(), Some("blocks COR-4"));
        assert_eq!(c.upstream[2].rows[0].line_issue_ids, vec![ids[3].clone()]);
        // Nearest first.
        assert_eq!(c.downstream.iter().map(|l| l.depth).collect::<Vec<_>>(), vec![1]);
        assert_eq!(keys(&c.downstream[0]), vec!["COR-5", "COR-7"]);
        assert_eq!(c.downstream[0].rows[0].line.as_deref(), Some("after COR-4"));
        assert_eq!(c.downstream[0].rows[1].line.as_deref(), Some("after COR-4"));
        assert!(c.related.is_empty());
        assert!(!c.more_beyond_depth);
    }

    #[test]
    fn related_and_duplicates_are_tagged_with_their_kind() {
        let rails = rails();
        let (core, ids) = core_with_issues(&rails, "related");
        core.add_link(ids[0].clone(), LinkKind::RelatesTo, ids[1].clone()).unwrap();
        core.add_link(ids[0].clone(), LinkKind::Duplicates, ids[2].clone()).unwrap();
        core.add_link(ids[3].clone(), LinkKind::Duplicates, ids[0].clone()).unwrap();
        let c = core.dependency_chain(ids[0].clone(), 3).unwrap().unwrap();
        let tagged: Vec<(&str, RelatedKind)> = c.related.iter().map(|r| (r.row.key.as_str(), r.kind)).collect();
        assert_eq!(
            tagged,
            vec![
                ("COR-2", RelatedKind::Relates),
                ("COR-3", RelatedKind::Duplicates),
                ("COR-4", RelatedKind::DuplicatedBy)
            ]
        );
        assert!(c.related.iter().all(|r| r.row.line.is_none()));
        assert!(c.upstream.is_empty() && c.downstream.is_empty());
    }

    #[test]
    fn more_beyond_depth_is_set_only_when_the_chain_goes_deeper() {
        let rails = rails();
        let (core, ids) = core_with_issues(&rails, "beyond");
        for (a, b) in [(1, 2), (2, 3), (3, 4), (4, 5)] {
            blocks(&core, &ids, a, b);
        }
        let at = |depth| core.dependency_chain(ids[0].clone(), depth).unwrap().unwrap();
        assert!(at(1).more_beyond_depth);
        assert!(at(3).more_beyond_depth);
        assert!(!at(4).more_beyond_depth);
        assert_eq!(at(1).downstream.len(), 1);
        assert_eq!(at(4).downstream.len(), 4);
        // Upstream beyond depth counts too.
        let up = core.dependency_chain(ids[4].clone(), 2).unwrap().unwrap();
        assert!(up.more_beyond_depth);
        assert_eq!(up.upstream.iter().map(|l| l.depth).collect::<Vec<_>>(), vec![2, 1]);
    }

    #[test]
    fn depth_is_clamped_and_unknown_issue_is_none() {
        let rails = rails();
        let (core, ids) = core_with_issues(&rails, "clamp");
        blocks(&core, &ids, 1, 2);
        assert_eq!(core.dependency_chain(ids[0].clone(), 0).unwrap().unwrap().depth, 1);
        assert_eq!(core.dependency_chain(ids[0].clone(), 9).unwrap().unwrap().depth, 5);
        assert!(core.dependency_chain("nope".into(), 3).unwrap().is_none());
    }

    #[test]
    fn levels_match_desktops_graph_for_the_same_data() {
        let rails = rails();
        let (core, ids) = core_with_issues(&rails, "parity");
        for (a, b) in [(1, 2), (1, 3), (2, 4), (3, 4), (4, 5), (6, 1), (7, 6)] {
            blocks(&core, &ids, a, b);
        }
        let conn = core.storage().open().unwrap();
        let team = jait_data::db::queries::get_issue(&conn, &ids[0]).unwrap().unwrap().team_id;
        let issues = jait_data::db::queries::issues_for_team(&conn, &team).unwrap();
        let lanes = jait_data::db::queries::lanes_for_team(&conn, &team).unwrap();
        let deps = jait_data::db::queries::all_issue_dependencies(&conn).unwrap();
        for focus in [0usize, 3, 4] {
            for depth in 1..=5usize {
                let g = jait_core::dep_graph::issue_graph(&ids[focus], &deps, &issues, &lanes, depth).unwrap();
                let c = core.dependency_chain(ids[focus].clone(), depth as u32).unwrap().unwrap();
                let ids_of = |ls: &[ChainLevel]| ls.iter().map(|l| (l.depth, l.rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>())).collect::<Vec<_>>();
                let want = |m: &std::collections::BTreeMap<usize, Vec<jait_core::models::Issue>>| {
                    m.iter().map(|(d, v)| (*d as u32, v.iter().map(|i| i.id.clone()).collect::<Vec<_>>())).collect::<Vec<_>>()
                };
                let mut up = want(&g.upstream);
                up.reverse();
                assert_eq!(ids_of(&c.upstream), up, "upstream focus {focus} depth {depth}");
                assert_eq!(ids_of(&c.downstream), want(&g.downstream), "downstream focus {focus} depth {depth}");
                assert_eq!(c.more_beyond_depth, g.truncated, "truncated focus {focus} depth {depth}");
            }
        }
    }
}
