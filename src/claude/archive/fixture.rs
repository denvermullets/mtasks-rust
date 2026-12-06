//! Shared test fixtures: a temp Claude home, a temp archive database and
//! transcript lines. Nothing here touches the real `~/.claude` or the live DB.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::Connection;

use super::Opener;
use crate::claude::transcript::reader::fixtures::assistant;
use crate::claude::watcher::test_support::TempDir;
use crate::claude::watcher::LiveSession;

pub struct Env {
    pub home: TempDir,
    pub db: TempDir,
}

impl Env {
    pub fn new() -> Self {
        Env { home: TempDir::new(), db: TempDir::new() }
    }

    pub fn opener(&self) -> Opener {
        opener_in(self.db.path())
    }

    pub fn conn(&self) -> Connection {
        (self.opener())().unwrap()
    }

    pub fn main_path(&self, session: &str) -> PathBuf {
        self.home.path().join("projects").join("-w-app").join(format!("{session}.jsonl"))
    }

    pub fn sub_path(&self, session: &str, agent: &str) -> PathBuf {
        self.home
            .path()
            .join("projects")
            .join("-w-app")
            .join(session)
            .join("subagents")
            .join(format!("agent-{agent}.jsonl"))
    }

    pub fn importer(&self) -> super::Importer {
        super::Importer::new(self.home.path(), self.opener())
    }
}

/// An opener for an archive database file inside `dir` (migrated on open).
pub fn opener_in(dir: &Path) -> Opener {
    let path = dir.join("archive.db");
    Arc::new(move || {
        let conn = Connection::open(&path)?;
        crate::db::migrations::run(&conn)?;
        Ok(conn)
    })
}

/// Appends `lines` (each ended with a newline) to `path`, creating it.
pub fn append(path: &Path, lines: &[String]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
    for l in lines {
        writeln!(f, "{l}").unwrap();
    }
}

/// Replaces the whole file.
pub fn write(path: &Path, lines: &[String]) {
    let _ = std::fs::remove_file(path);
    append(path, lines);
}

/// A main-thread assistant line: response `id` at `ts` with `input`/`output` tokens
/// (the Opus 5.5 fixture model, no cache).
pub fn msg(id: &str, ts: &str, input: u64, output: u64) -> String {
    assistant(id, ts, input, output, 0, 0)
}

/// A Subagent's assistant line.
pub fn sub_msg(id: &str, agent: &str, ts: &str, input: u64) -> String {
    assistant(id, ts, input, 1, 0, 0).replacen(
        r#"{"type":"assistant","#,
        &format!(r#"{{"isSidechain":true,"agentId":"{agent}","type":"assistant","#),
        1,
    )
}

pub fn live(session: &str, transcript: PathBuf) -> LiveSession {
    LiveSession {
        pid: 1,
        session_id: session.into(),
        cwd: None,
        status: None,
        status_updated_at: None,
        kind: None,
        name: None,
        transcript: Some(transcript),
        terminal: None,
    }
}

pub fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}
