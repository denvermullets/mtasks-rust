//! @ and # suggestion queries for the editor (JRAN-61, ADR 0019). The matching,
//! ranking, cap and insert text are desktop's own (`jait_core::mentions`), so
//! the phone and the desktop agree for the same input.

use jait_core::mentions::{self, Suggestion};
use jait_data::db::queries;

use crate::{CoreError, JaitCore};

/// One row in the suggestion list.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EditorSuggestion {
    /// Primary text: the member's name, or the issue key ("COR-12").
    pub label: String,
    /// Secondary text: the member's email, or the issue title.
    pub detail: String,
    /// Replaces the typed `@query` / `#query` (trigger included); ends with a
    /// space, e.g. "@Ann Lee " or "COR-12 ".
    pub insert: String,
}

impl From<Suggestion> for EditorSuggestion {
    fn from(s: Suggestion) -> Self {
        Self { label: s.label, detail: s.detail, insert: s.insert }
    }
}

fn storage(e: impl std::fmt::Display) -> CoreError {
    CoreError::Storage(e.to_string())
}

#[uniffi::export]
impl JaitCore {
    /// Members of `team_id` whose name contains `query` (ignoring case), at
    /// most six, in name order. `query` is what follows the `@`, may be empty
    /// (everyone, first six) and is not trimmed. Synchronous SQLite read: call
    /// it off the main thread.
    pub fn suggest_members(&self, team_id: String, query: String) -> Result<Vec<EditorSuggestion>, CoreError> {
        let conn = self.storage().open().map_err(storage)?;
        let members = queries::members_for_team(&conn, &team_id).map_err(storage)?;
        Ok(mentions::member_suggestions(&members, &query).into_iter().map(Into::into).collect())
    }

    /// Issues of `team_id` matching `query` (what follows the `#`): an exact
    /// number ("12", "COR-12") or a title substring, at most six, newest number
    /// first. `exclude_issue_id` (the open issue, or empty) is never offered, so
    /// an issue cannot reference itself. A blank query matches nothing.
    pub fn suggest_issues(
        &self,
        team_id: String,
        exclude_issue_id: String,
        query: String,
    ) -> Result<Vec<EditorSuggestion>, CoreError> {
        let conn = self.storage().open().map_err(storage)?;
        let Some(team) = queries::all_teams(&conn).map_err(storage)?.into_iter().find(|t| t.id == team_id) else {
            return Ok(vec![]);
        };
        let issues = queries::issues_for_team(&conn, &team_id).map_err(storage)?;
        Ok(mentions::issue_suggestions(&issues, &team.identifier, &exclude_issue_id, &query)
            .into_iter()
            .map(Into::into)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn core(tag: &str) -> Arc<JaitCore> {
        let d = std::env::temp_dir().join(format!("jait-ffi-suggest-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        JaitCore::new(d.join("jait.db").to_string_lossy().into(), d.join("files").to_string_lossy().into()).unwrap()
    }

    const T: &str = "2026-01-01T00:00:00.000Z";

    fn seed_team(core: &JaitCore, id: &str, ident: &str) {
        let c = core.storage().open().unwrap();
        c.execute(
            "INSERT INTO teams (id, name, identifier, created_at, updated_at) VALUES (?1, ?1, ?2, ?3, ?3)",
            rusqlite::params![id, ident, T],
        )
        .unwrap();
        c.execute(
            "INSERT INTO lanes (id, team_id, name, position, created_at, updated_at) VALUES (?1, ?2, 'Todo', 1, ?3, ?3)",
            rusqlite::params![format!("lane-{id}"), id, T],
        )
        .unwrap();
    }

    fn seed_member(core: &JaitCore, id: &str, name: &str, email: &str, teams: &[&str]) {
        let c = core.storage().open().unwrap();
        c.execute(
            "INSERT INTO members (id, team_id, name, email, created_at, updated_at) VALUES (?1, ?5, ?2, ?3, ?4, ?4)",
            rusqlite::params![id, name, email, T, teams[0]],
        )
        .unwrap();
        for t in teams {
            c.execute(
                "INSERT OR IGNORE INTO team_memberships (team_id, member_id) VALUES (?1, ?2)",
                rusqlite::params![t, id],
            )
            .unwrap();
        }
    }

    fn seed_issue(core: &JaitCore, id: &str, team: &str, number: i32, title: &str) {
        let c = core.storage().open().unwrap();
        c.execute(
            "INSERT INTO issues (id, title, priority, team_number, lane_id, team_id, created_at, updated_at)
             VALUES (?1, ?2, 4, ?3, ?4, ?5, ?6, ?6)",
            rusqlite::params![id, title, number, format!("lane-{team}"), team, T],
        )
        .unwrap();
    }

    #[test]
    fn members_match_by_name_substring_with_desktop_insert_text() {
        let core = core("members");
        seed_team(&core, "t1", "COR");
        seed_member(&core, "m1", "Ann Lee", "ann@example.com", &["t1"]);
        seed_member(&core, "m2", "Joanna", "jo@example.com", &["t1"]);
        seed_member(&core, "m3", "Bob", "bob@example.com", &["t1"]);

        let got = core.suggest_members("t1".into(), "ANN".into()).unwrap();

        assert_eq!(
            got,
            vec![
                EditorSuggestion { label: "Ann Lee".into(), detail: "ann@example.com".into(), insert: "@Ann Lee ".into() },
                EditorSuggestion { label: "Joanna".into(), detail: "jo@example.com".into(), insert: "@Joanna ".into() },
            ]
        );
    }

    #[test]
    fn an_empty_member_query_lists_the_first_six_and_other_teams_are_excluded() {
        let core = core("members-cap");
        seed_team(&core, "t1", "COR");
        seed_team(&core, "t2", "OPS");
        for i in 0..8 {
            seed_member(&core, &format!("m{i}"), &format!("Member {i}"), &format!("x{i}@example.com"), &["t1"]);
        }
        seed_member(&core, "other", "Aaron Elsewhere", "a@example.com", &["t2"]);

        let got = core.suggest_members("t1".into(), String::new()).unwrap();

        let names: Vec<_> = got.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(names, ["Member 0", "Member 1", "Member 2", "Member 3", "Member 4", "Member 5"]);
    }

    #[test]
    fn issues_match_by_key_number_or_title_newest_first_without_the_open_one() {
        let core = core("issues");
        seed_team(&core, "t1", "COR");
        seed_issue(&core, "i1", "t1", 1, "Login bug");
        seed_issue(&core, "i2", "t1", 2, "Fix login redirect");
        seed_issue(&core, "i12", "t1", 12, "Unrelated");

        let by_title = core.suggest_issues("t1".into(), "i1".into(), "LOGIN".into()).unwrap();
        assert_eq!(
            by_title,
            vec![EditorSuggestion { label: "COR-2".into(), detail: "Fix login redirect".into(), insert: "COR-2 ".into() }]
        );

        for q in ["12", "cor-12"] {
            let got = core.suggest_issues("t1".into(), String::new(), q.into()).unwrap();
            assert_eq!(got.iter().map(|s| s.label.as_str()).collect::<Vec<_>>(), ["COR-12"], "{q}");
        }
        assert!(core.suggest_issues("t1".into(), String::new(), "ops-12".into()).unwrap().is_empty());
        assert!(core.suggest_issues("t1".into(), String::new(), "  ".into()).unwrap().is_empty());
        assert!(core.suggest_issues("nope".into(), String::new(), "login".into()).unwrap().is_empty());
    }

    #[test]
    fn issue_suggestions_are_capped_at_six_newest_first() {
        let core = core("issues-cap");
        seed_team(&core, "t1", "COR");
        for n in 1..=9 {
            seed_issue(&core, &format!("i{n}"), "t1", n, "Same title");
        }

        let got = core.suggest_issues("t1".into(), String::new(), "same".into()).unwrap();

        assert_eq!(got.iter().map(|s| s.label.as_str()).collect::<Vec<_>>(), ["COR-9", "COR-8", "COR-7", "COR-6", "COR-5", "COR-4"]);
    }
}
