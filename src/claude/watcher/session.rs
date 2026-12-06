//! One Claude Code pid file (`sessions/<pid>.json`), read tolerantly.
//!
//! The format is undocumented and changes between Claude Code releases, so
//! every field is optional and unknown fields are ignored.

use serde_json::Value;

/// What Claude Code says a session is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Busy,
    Shell,
    Idle,
    Waiting,
    /// A status word this version doesn't know.
    Other(String),
}

impl Status {
    fn parse(word: &str) -> Status {
        match word {
            "busy" => Status::Busy,
            "shell" => Status::Shell,
            "idle" => Status::Idle,
            "waiting" => Status::Waiting,
            other => Status::Other(other.to_string()),
        }
    }
}

/// The fields of a pid file the watcher uses. All optional but the pid, which
/// comes from the file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PidFile {
    pub pid: i32,
    pub session_id: Option<String>,
    pub cwd: Option<String>,
    pub status: Option<Status>,
    /// Epoch milliseconds.
    pub status_updated_at: Option<i64>,
    /// The process start time as Claude Code wrote it (a `ps` style date, or
    /// a number). Guards against pid reuse.
    pub proc_start: Option<String>,
    pub kind: Option<String>,
    pub name: Option<String>,
}

/// The pid from a `sessions/` file name: `<digits>.json` only. Everything
/// else (including the neighbouring `*.key` files) is never opened.
pub fn pid_from_file_name(name: &str) -> Option<i32> {
    let stem = name.strip_suffix(".json")?;
    if stem.is_empty() || !stem.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    stem.parse().ok()
}

/// Parses a pid file's text. `None` when it isn't a JSON object (a torn or
/// foreign file); a missing field is just `None` in the result.
pub fn parse(pid: i32, text: &str) -> Option<PidFile> {
    let value: Value = serde_json::from_str(text).ok()?;
    let obj = value.as_object()?;
    let string = |key: &str| {
        obj.get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    Some(PidFile {
        pid,
        session_id: string("sessionId"),
        cwd: string("cwd"),
        status: string("status").map(|s| Status::parse(&s)),
        status_updated_at: obj.get("statusUpdatedAt").and_then(Value::as_i64),
        proc_start: match obj.get("procStart") {
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            Some(Value::Number(n)) => Some(n.to_string()),
            _ => None,
        },
        kind: string("kind"),
        name: string("name"),
    })
}
