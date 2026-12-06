//! The Session archive's local tables: Claude sessions and their Subagents.
//! Local to this device only; nothing here is ever enqueued for Data sync.

use rusqlite::{params, Connection, OptionalExtension, Result, Row};

/// One Claude session. Optional fields are `None` until the transcript
/// shows them; an upsert never blanks a value an earlier one stored.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClaudeSession {
    pub session_id: String,
    pub cwd: Option<String>,
    pub git_branch: Option<String>,
    /// Latest `ai-title`.
    pub title: Option<String>,
    /// The full first prompt, never truncated.
    pub first_prompt: Option<String>,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub version: Option<String>,
    pub compaction_count: i64,
}

/// One Subagent, keyed by (session id, agent id).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClaudeSubagent {
    pub session_id: String,
    pub agent_id: String,
    pub agent_type: Option<String>,
    pub description: Option<String>,
    pub model: Option<String>,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
}

const SESSION_COLS: &str =
    "session_id, cwd, git_branch, title, first_prompt, started_at, ended_at, version, compaction_count";

fn session_from_row(r: &Row) -> Result<ClaudeSession> {
    Ok(ClaudeSession {
        session_id: r.get(0)?,
        cwd: r.get(1)?,
        git_branch: r.get(2)?,
        title: r.get(3)?,
        first_prompt: r.get(4)?,
        started_at: r.get(5)?,
        ended_at: r.get(6)?,
        version: r.get(7)?,
        compaction_count: r.get(8)?,
    })
}

/// Insert the session, or update it: present fields replace stored ones,
/// absent fields keep what is stored. The compaction count always replaces.
pub fn upsert_session(conn: &Connection, s: &ClaudeSession) -> Result<()> {
    conn.execute(
        "INSERT INTO claude_sessions
            (session_id, cwd, git_branch, title, first_prompt, started_at, ended_at, version, compaction_count)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(session_id) DO UPDATE SET
            cwd = COALESCE(excluded.cwd, cwd),
            git_branch = COALESCE(excluded.git_branch, git_branch),
            title = COALESCE(excluded.title, title),
            first_prompt = COALESCE(excluded.first_prompt, first_prompt),
            started_at = COALESCE(excluded.started_at, started_at),
            ended_at = COALESCE(excluded.ended_at, ended_at),
            version = COALESCE(excluded.version, version),
            compaction_count = excluded.compaction_count",
        params![
            s.session_id,
            s.cwd,
            s.git_branch,
            s.title,
            s.first_prompt,
            s.started_at,
            s.ended_at,
            s.version,
            s.compaction_count
        ],
    )?;
    Ok(())
}

pub fn get_session(conn: &Connection, session_id: &str) -> Result<Option<ClaudeSession>> {
    conn.query_row(
        &format!("SELECT {SESSION_COLS} FROM claude_sessions WHERE session_id = ?1"),
        params![session_id],
        session_from_row,
    )
    .optional()
}

/// Every session, newest start first (sessions without a start last).
pub fn list_sessions(conn: &Connection) -> Result<Vec<ClaudeSession>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {SESSION_COLS} FROM claude_sessions
         ORDER BY started_at IS NULL, started_at DESC, session_id"
    ))?;
    let rows = stmt.query_map([], session_from_row)?;
    rows.collect()
}

/// Insert the Subagent, or update it with the same keep-what-is-stored rule.
pub fn upsert_subagent(conn: &Connection, a: &ClaudeSubagent) -> Result<()> {
    conn.execute(
        "INSERT INTO claude_subagents
            (session_id, agent_id, agent_type, description, model, started_at, ended_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(session_id, agent_id) DO UPDATE SET
            agent_type = COALESCE(excluded.agent_type, agent_type),
            description = COALESCE(excluded.description, description),
            model = COALESCE(excluded.model, model),
            started_at = COALESCE(excluded.started_at, started_at),
            ended_at = COALESCE(excluded.ended_at, ended_at)",
        params![a.session_id, a.agent_id, a.agent_type, a.description, a.model, a.started_at, a.ended_at],
    )?;
    Ok(())
}

/// A session's Subagents, earliest start first.
pub fn list_subagents(conn: &Connection, session_id: &str) -> Result<Vec<ClaudeSubagent>> {
    let mut stmt = conn.prepare(
        "SELECT session_id, agent_id, agent_type, description, model, started_at, ended_at
         FROM claude_subagents WHERE session_id = ?1
         ORDER BY started_at IS NULL, started_at, agent_id",
    )?;
    let rows = stmt.query_map(params![session_id], |r| {
        Ok(ClaudeSubagent {
            session_id: r.get(0)?,
            agent_id: r.get(1)?,
            agent_type: r.get(2)?,
            description: r.get(3)?,
            model: r.get(4)?,
            started_at: r.get(5)?,
            ended_at: r.get(6)?,
        })
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::migrations;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        migrations::run(&conn).unwrap();
        conn
    }

    fn sess(id: &str, start: &str) -> ClaudeSession {
        ClaudeSession { session_id: id.into(), started_at: Some(start.into()), ..Default::default() }
    }

    #[test]
    fn a_session_round_trips_and_a_later_upsert_keeps_stored_fields() {
        let c = mem();
        let long = "x".repeat(10_000);
        upsert_session(
            &c,
            &ClaudeSession {
                session_id: "s1".into(),
                cwd: Some("/work/api".into()),
                git_branch: Some("main".into()),
                first_prompt: Some(long.clone()),
                started_at: Some("2026-12-01T10:00:00Z".into()),
                version: Some("2.1.330".into()),
                ..Default::default()
            },
        )
        .unwrap();
        upsert_session(
            &c,
            &ClaudeSession {
                session_id: "s1".into(),
                title: Some("Fix login".into()),
                ended_at: Some("2026-12-01T11:00:00Z".into()),
                compaction_count: 2,
                ..Default::default()
            },
        )
        .unwrap();
        let got = get_session(&c, "s1").unwrap().unwrap();
        assert_eq!(got.cwd.as_deref(), Some("/work/api"));
        assert_eq!(got.first_prompt.as_deref(), Some(long.as_str()));
        assert_eq!(got.title.as_deref(), Some("Fix login"));
        assert_eq!(got.ended_at.as_deref(), Some("2026-12-01T11:00:00Z"));
        assert_eq!(got.compaction_count, 2);
        assert_eq!(get_session(&c, "nope").unwrap(), None);
    }

    #[test]
    fn sessions_list_newest_first() {
        let c = mem();
        upsert_session(&c, &sess("old", "2026-11-01T00:00:00Z")).unwrap();
        upsert_session(&c, &sess("new", "2026-12-01T00:00:00Z")).unwrap();
        let ids: Vec<_> = list_sessions(&c).unwrap().into_iter().map(|s| s.session_id).collect();
        assert_eq!(ids, ["new", "old"]);
    }

    #[test]
    fn subagents_are_keyed_by_session_and_agent() {
        let c = mem();
        let a = |s: &str, id: &str, start: &str| ClaudeSubagent {
            session_id: s.into(),
            agent_id: id.into(),
            agent_type: Some("Explore".into()),
            started_at: Some(start.into()),
            ..Default::default()
        };
        upsert_subagent(&c, &a("s1", "a2", "2026-12-01T10:05:00Z")).unwrap();
        upsert_subagent(&c, &a("s1", "a1", "2026-12-01T10:01:00Z")).unwrap();
        upsert_subagent(&c, &a("s2", "a1", "2026-12-01T10:02:00Z")).unwrap();
        upsert_subagent(
            &c,
            &ClaudeSubagent {
                session_id: "s1".into(),
                agent_id: "a1".into(),
                description: Some("find usages".into()),
                model: Some("claude-haiku-4-5".into()),
                ended_at: Some("2026-12-01T10:03:00Z".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let subs = list_subagents(&c, "s1").unwrap();
        assert_eq!(subs.len(), 2);
        assert_eq!(subs[0].agent_id, "a1");
        assert_eq!(subs[0].agent_type.as_deref(), Some("Explore"));
        assert_eq!(subs[0].description.as_deref(), Some("find usages"));
        assert_eq!(subs[0].ended_at.as_deref(), Some("2026-12-01T10:03:00Z"));
        assert_eq!(list_subagents(&c, "s2").unwrap().len(), 1);
    }

    #[test]
    fn archive_writes_never_reach_the_sync_queue() {
        let c = mem();
        upsert_session(&c, &sess("s1", "2026-12-01T00:00:00Z")).unwrap();
        upsert_subagent(
            &c,
            &ClaudeSubagent { session_id: "s1".into(), agent_id: "a1".into(), ..Default::default() },
        )
        .unwrap();
        let n: i64 = c.query_row("SELECT COUNT(*) FROM sync_queue", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn the_tables_appear_when_upgrading_a_v51_database() {
        let conn = Connection::open_in_memory().unwrap();
        migrations::run(&conn).unwrap();
        // Forget everything from 52 on: what is left is a v51-shaped database.
        conn.execute_batch(
            "DROP TABLE claude_sessions; DROP TABLE claude_subagents;
             DELETE FROM schema_migrations WHERE version >= 52;",
        )
        .unwrap();
        migrations::run(&conn).unwrap();
        upsert_session(&conn, &sess("s1", "2026-12-01T00:00:00Z")).unwrap();
        assert!(get_session(&conn, "s1").unwrap().is_some());
    }
}
