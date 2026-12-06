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
#[cfg(test)]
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

/// Token counts for one (session, agent, model, hour) key. `agent_id` is
/// `None` for the session's own main thread. Used both as a delta to add and
/// as a stored row. Cost is never stored.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TokenBucket {
    pub session_id: String,
    pub agent_id: Option<String>,
    pub model: String,
    /// The hour's start, ISO `YYYY-MM-DDTHH:00:00Z`.
    pub hour: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_write_5m_tokens: i64,
    pub cache_write_1h_tokens: i64,
    pub cache_read_tokens: i64,
    pub requests: i64,
}

/// How far one source file has been imported.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportCursor {
    pub path: String,
    pub byte_offset: i64,
    pub size: i64,
    /// Hash of the file's first 4 KB; a change means the file was rewritten.
    pub prefix_hash: String,
}

/// Write a batch of bucket deltas (added onto any existing bucket with the
/// same key) and the cursors of the files they came from, in one transaction:
/// all of it commits or none of it does.
#[cfg(test)]
pub fn write_batch(conn: &mut Connection, deltas: &[TokenBucket], cursors: &[ImportCursor]) -> Result<()> {
    write_flush(conn, &Flush { buckets: deltas.to_vec(), cursors: cursors.to_vec(), ..Flush::default() })
}

/// Everything one importer flush writes. `resets` run first, so a re-imported
/// thread's old buckets are gone before its fresh ones are added.
#[derive(Debug, Clone, Default)]
pub struct Flush {
    pub resets: Vec<Reset>,
    pub sessions: Vec<ClaudeSession>,
    pub subagents: Vec<ClaudeSubagent>,
    pub buckets: Vec<TokenBucket>,
    pub cursors: Vec<ImportCursor>,
}

/// One thread (`agent_id` `None` is the main thread) to re-import from the
/// start: its buckets and its files' cursors are dropped.
#[derive(Debug, Clone, PartialEq)]
pub struct Reset {
    pub session_id: String,
    pub agent_id: Option<String>,
    pub cursor_paths: Vec<String>,
}

/// Write a whole flush (resets, session and Subagent rows, bucket deltas and
/// cursors) in one transaction, so a crash leaves cursors and counts agreeing.
pub fn write_flush(conn: &mut Connection, flush: &Flush) -> Result<()> {
    let tx = conn.transaction()?;
    for r in &flush.resets {
        delete_buckets(&tx, &r.session_id, r.agent_id.as_deref())?;
        for p in &r.cursor_paths {
            delete_cursor(&tx, p)?;
        }
    }
    for s in &flush.sessions {
        upsert_session(&tx, s)?;
    }
    for a in &flush.subagents {
        upsert_subagent(&tx, a)?;
    }
    {
        let deltas = &flush.buckets;
        let cursors = &flush.cursors;
        let mut add = tx.prepare_cached(
            "INSERT INTO claude_token_buckets
                (session_id, agent_id, model, hour, input_tokens, output_tokens,
                 cache_write_5m_tokens, cache_write_1h_tokens, cache_read_tokens, requests)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(session_id, agent_id, model, hour) DO UPDATE SET
                input_tokens = input_tokens + excluded.input_tokens,
                output_tokens = output_tokens + excluded.output_tokens,
                cache_write_5m_tokens = cache_write_5m_tokens + excluded.cache_write_5m_tokens,
                cache_write_1h_tokens = cache_write_1h_tokens + excluded.cache_write_1h_tokens,
                cache_read_tokens = cache_read_tokens + excluded.cache_read_tokens,
                requests = requests + excluded.requests",
        )?;
        for d in deltas {
            add.execute(params![
                d.session_id,
                d.agent_id.as_deref().unwrap_or(""),
                d.model,
                d.hour,
                d.input_tokens,
                d.output_tokens,
                d.cache_write_5m_tokens,
                d.cache_write_1h_tokens,
                d.cache_read_tokens,
                d.requests
            ])?;
        }
        let mut cur = tx.prepare_cached(
            "INSERT INTO claude_import_cursors (path, byte_offset, size, prefix_hash)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(path) DO UPDATE SET
                byte_offset = excluded.byte_offset, size = excluded.size, prefix_hash = excluded.prefix_hash",
        )?;
        for c in cursors {
            cur.execute(params![c.path, c.byte_offset, c.size, c.prefix_hash])?;
        }
    }
    tx.commit()
}

/// Every bucket of a session (main thread and Subagents), oldest hour first.
#[cfg(test)]
pub fn list_buckets(conn: &Connection, session_id: &str) -> Result<Vec<TokenBucket>> {
    let mut stmt = conn.prepare(
        "SELECT session_id, agent_id, model, hour, input_tokens, output_tokens,
                cache_write_5m_tokens, cache_write_1h_tokens, cache_read_tokens, requests
         FROM claude_token_buckets WHERE session_id = ?1
         ORDER BY hour, agent_id, model",
    )?;
    let rows = stmt.query_map(params![session_id], |r| {
        let agent: String = r.get(1)?;
        Ok(TokenBucket {
            session_id: r.get(0)?,
            agent_id: if agent.is_empty() { None } else { Some(agent) },
            model: r.get(2)?,
            hour: r.get(3)?,
            input_tokens: r.get(4)?,
            output_tokens: r.get(5)?,
            cache_write_5m_tokens: r.get(6)?,
            cache_write_1h_tokens: r.get(7)?,
            cache_read_tokens: r.get(8)?,
            requests: r.get(9)?,
        })
    })?;
    rows.collect()
}

/// Drop every bucket of one session thread (`agent_id` `None` is the main
/// thread) so its file can be re-imported from the start without double
/// counting.
pub fn delete_buckets(conn: &Connection, session_id: &str, agent_id: Option<&str>) -> Result<usize> {
    conn.execute(
        "DELETE FROM claude_token_buckets WHERE session_id = ?1 AND agent_id = ?2",
        params![session_id, agent_id.unwrap_or("")],
    )
}

#[cfg(test)]
pub fn get_cursor(conn: &Connection, path: &str) -> Result<Option<ImportCursor>> {
    conn.query_row(
        "SELECT path, byte_offset, size, prefix_hash FROM claude_import_cursors WHERE path = ?1",
        params![path],
        |r| Ok(ImportCursor { path: r.get(0)?, byte_offset: r.get(1)?, size: r.get(2)?, prefix_hash: r.get(3)? }),
    )
    .optional()
}

/// The transcript parser version the archive was built with (0: none stored,
/// i.e. built before versions were kept).
pub fn parser_version(conn: &Connection) -> Result<u32> {
    let value: Option<String> = conn
        .query_row("SELECT value FROM claude_archive_meta WHERE key = 'parser_version'", [], |r| r.get(0))
        .optional()?;
    Ok(value.and_then(|v| v.parse().ok()).unwrap_or(0))
}

pub fn set_parser_version(conn: &Connection, version: u32) -> Result<()> {
    conn.execute(
        "INSERT INTO claude_archive_meta (key, value) VALUES ('parser_version', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![version.to_string()],
    )?;
    Ok(())
}

/// Every saved cursor.
pub fn all_cursors(conn: &Connection) -> Result<Vec<ImportCursor>> {
    let mut stmt = conn.prepare("SELECT path, byte_offset, size, prefix_hash FROM claude_import_cursors")?;
    let rows = stmt.query_map([], |r| {
        Ok(ImportCursor { path: r.get(0)?, byte_offset: r.get(1)?, size: r.get(2)?, prefix_hash: r.get(3)? })
    })?;
    rows.collect()
}

/// Forget a file's cursor (it will be imported from the start next time).
pub fn delete_cursor(conn: &Connection, path: &str) -> Result<()> {
    conn.execute("DELETE FROM claude_import_cursors WHERE path = ?1", params![path])?;
    Ok(())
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

    fn bucket(session: &str, agent: Option<&str>, model: &str, hour: &str, input: i64) -> TokenBucket {
        TokenBucket {
            session_id: session.into(),
            agent_id: agent.map(String::from),
            model: model.into(),
            hour: hour.into(),
            input_tokens: input,
            output_tokens: 2,
            cache_write_5m_tokens: 3,
            cache_write_1h_tokens: 4,
            cache_read_tokens: 5,
            requests: 1,
        }
    }

    fn cursor(path: &str, offset: i64) -> ImportCursor {
        ImportCursor { path: path.into(), byte_offset: offset, size: offset, prefix_hash: "h".into() }
    }

    #[test]
    fn writing_the_same_bucket_key_twice_adds_the_counts() {
        let mut c = mem();
        let b = bucket("s1", None, "m", "2026-12-01T10:00:00Z", 100);
        write_batch(&mut c, &[b.clone()], &[]).unwrap();
        write_batch(&mut c, &[b.clone(), b], &[]).unwrap();
        let got = list_buckets(&c, "s1").unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].input_tokens, 300);
        assert_eq!(got[0].output_tokens, 6);
        assert_eq!(got[0].cache_write_5m_tokens, 9);
        assert_eq!(got[0].cache_write_1h_tokens, 12);
        assert_eq!(got[0].cache_read_tokens, 15);
        assert_eq!(got[0].requests, 3);
        assert_eq!(got[0].agent_id, None);
    }

    #[test]
    fn main_thread_and_subagent_buckets_are_separate_keys() {
        let mut c = mem();
        write_batch(
            &mut c,
            &[
                bucket("s1", None, "m", "2026-12-01T10:00:00Z", 1),
                bucket("s1", Some("a1"), "m", "2026-12-01T10:00:00Z", 2),
                bucket("s1", Some("a1"), "m2", "2026-12-01T10:00:00Z", 3),
            ],
            &[],
        )
        .unwrap();
        assert_eq!(list_buckets(&c, "s1").unwrap().len(), 3);
    }

    #[test]
    fn buckets_and_cursors_commit_together_or_not_at_all() {
        let mut c = mem();
        write_batch(&mut c, &[bucket("s1", None, "m", "2026-12-01T10:00:00Z", 1)], &[cursor("/a", 10)]).unwrap();
        assert_eq!(get_cursor(&c, "/a").unwrap().unwrap().byte_offset, 10);

        c.execute_batch(
            "CREATE TRIGGER fail_cursor BEFORE INSERT ON claude_import_cursors
             WHEN NEW.path = '/bad' BEGIN SELECT RAISE(ABORT, 'forced'); END;",
        )
        .unwrap();
        let res = write_batch(
            &mut c,
            &[bucket("s1", None, "m", "2026-12-01T10:00:00Z", 50), bucket("s2", None, "m", "2026-12-01T10:00:00Z", 7)],
            &[cursor("/a", 99), cursor("/bad", 5)],
        );
        assert!(res.is_err());
        assert_eq!(list_buckets(&c, "s1").unwrap()[0].input_tokens, 1);
        assert!(list_buckets(&c, "s2").unwrap().is_empty());
        assert_eq!(get_cursor(&c, "/a").unwrap().unwrap().byte_offset, 10);
        assert_eq!(get_cursor(&c, "/bad").unwrap(), None);
    }

    #[test]
    fn deleting_a_threads_buckets_leaves_the_others_for_reimport() {
        let mut c = mem();
        write_batch(
            &mut c,
            &[
                bucket("s1", None, "m", "2026-12-01T10:00:00Z", 1),
                bucket("s1", None, "m", "2026-12-01T11:00:00Z", 1),
                bucket("s1", Some("a1"), "m", "2026-12-01T10:00:00Z", 2),
                bucket("s2", None, "m", "2026-12-01T10:00:00Z", 3),
            ],
            &[cursor("/s1.jsonl", 40)],
        )
        .unwrap();
        assert_eq!(delete_buckets(&c, "s1", None).unwrap(), 2);
        delete_cursor(&c, "/s1.jsonl").unwrap();
        let left = list_buckets(&c, "s1").unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].agent_id.as_deref(), Some("a1"));
        assert_eq!(list_buckets(&c, "s2").unwrap().len(), 1);
        assert_eq!(get_cursor(&c, "/s1.jsonl").unwrap(), None);
        write_batch(&mut c, &[bucket("s1", None, "m", "2026-12-01T10:00:00Z", 9)], &[]).unwrap();
        assert_eq!(list_buckets(&c, "s1").unwrap()[0].input_tokens, 9);
    }

    #[test]
    fn bucket_and_cursor_writes_never_reach_the_sync_queue() {
        let mut c = mem();
        write_batch(&mut c, &[bucket("s1", None, "m", "2026-12-01T10:00:00Z", 1)], &[cursor("/a", 1)]).unwrap();
        let n: i64 = c.query_row("SELECT COUNT(*) FROM sync_queue", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn the_tables_appear_when_upgrading_a_v51_database() {
        let conn = Connection::open_in_memory().unwrap();
        migrations::run(&conn).unwrap();
        // Forget the Claude archive migrations (52-54): what is left is a v51-shaped
        // database as far as they are concerned. Later ones that add columns stay.
        conn.execute_batch(
            "DROP TABLE claude_sessions; DROP TABLE claude_subagents;
             DROP TABLE claude_token_buckets; DROP TABLE claude_import_cursors;
             DROP TABLE claude_archive_meta;
             DELETE FROM schema_migrations WHERE version BETWEEN 52 AND 54;",
        )
        .unwrap();
        migrations::run(&conn).unwrap();
        upsert_session(&conn, &sess("s1", "2026-12-01T00:00:00Z")).unwrap();
        assert!(get_session(&conn, "s1").unwrap().is_some());
    }
}
