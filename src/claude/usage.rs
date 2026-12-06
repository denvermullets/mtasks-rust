//! Usage: the plan's 5h and weekly windows, read from Claude Code's status
//! line (ADR 0006). A small shell script, installed only by "Set up Usage",
//! keeps `rate_limits` from the status-line JSON in the Usage file; the
//! watcher reads that file. This module owns the file's path and shape (the
//! single source for the writer and every reader), the script text, and Set up
//! / Remove of the script in Claude's settings.
//!
//! Nothing here reads Claude Code's login token, the Keychain or any `*.key`
//! file, calls Anthropic, or runs `claude`.

// The watcher and the Usage bar (other tickets) are the readers; until they
// land, the reading side is only exercised by tests.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

/// The Usage file, in the app data folder. The script rewrites it only when
/// its content changed, so its mtime is "when these numbers last changed".
pub const USAGE_FILE_NAME: &str = "claude-usage.json";
/// The status-line command Claude Code runs.
pub const SCRIPT_FILE_NAME: &str = "claude-usage-statusline.sh";
/// The user's previous status-line command, one line, for the script to chain.
/// Absent or empty: the script prints nothing.
const PREVIOUS_COMMAND_FILE_NAME: &str = "claude-usage-previous-command";
/// What Set up recorded so Remove can restore it exactly.
const SETUP_RECORD_FILE_NAME: &str = "claude-usage-setup.json";

/// Where the script writes the Usage file, and the watcher reads it.
pub fn usage_file_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(USAGE_FILE_NAME)
}

/// Where the Usage script lives.
pub fn script_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(SCRIPT_FILE_NAME)
}

/// One rate-limit window as Claude Code reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageWindow {
    pub used_percentage: f64,
    /// Unix seconds when the window resets.
    pub resets_at: Option<i64>,
}

/// The Usage file's content. The file is one JSON object:
/// `{"rate_limits": {"five_hour": {"used_percentage": 12.5, "resets_at": 1765000000},
/// "seven_day": {...}} | null, "context_window_size": 200000 | null}`.
/// `rate_limits: null` means "no plan usage" (API key, Console, Bedrock,
/// Vertex or logged out).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UsageReading {
    /// False when the file says there is no plan usage.
    pub has_plan_usage: bool,
    pub five_hour: Option<UsageWindow>,
    pub seven_day: Option<UsageWindow>,
    pub context_window_size: Option<u64>,
}

/// Parse the Usage file's text. Tolerant: unknown fields are ignored, and
/// text that isn't a JSON object gives `None`.
pub fn parse_usage_file(text: &str) -> Option<UsageReading> {
    let v: Value = serde_json::from_str(text).ok()?;
    let obj = v.as_object()?;
    let window = |rl: &Value, key: &str| -> Option<UsageWindow> {
        let w = rl.get(key)?;
        Some(UsageWindow {
            used_percentage: w.get("used_percentage")?.as_f64()?,
            resets_at: w.get("resets_at").and_then(|r| r.as_f64()).map(|r| r as i64),
        })
    };
    let rl = obj.get("rate_limits").filter(|r| r.is_object());
    Some(UsageReading {
        has_plan_usage: rl.is_some(),
        five_hour: rl.and_then(|r| window(r, "five_hour")),
        seven_day: rl.and_then(|r| window(r, "seven_day")),
        context_window_size: obj.get("context_window_size").and_then(|c| c.as_u64()),
    })
}

/// Read the Usage file; `None` when it doesn't exist (yet) or isn't readable.
pub fn read_usage_file(app_data_dir: &Path) -> Option<UsageReading> {
    parse_usage_file(&std::fs::read_to_string(usage_file_path(app_data_dir)).ok()?)
}

/// The Usage script. It finds its own folder from `$0`, so no paths are baked
/// in. Per call it costs a `cat`, one or two `plutil` runs and a compare; it
/// writes (temp then rename) only when the reading changed.
pub const SCRIPT: &str = r#"#!/bin/sh
# JAIT Usage script: Claude Code runs this as its status line. It keeps only
# rate_limits (and the context window size) in claude-usage.json next to this
# script, then passes the JSON on to the status line command you had before.
# Remove it from JAIT's Settings to put your old setting back.
dir=$(dirname "$0")
input=$(cat)
rl=$(printf '%s' "$input" | plutil -extract rate_limits json -o - - 2>/dev/null)
ok=1
if [ -z "$rl" ]; then
  if printf '%s' "$input" | plutil -convert json -o /dev/null - >/dev/null 2>&1; then
    rl=null
  else
    ok=0
  fi
fi
if [ "$ok" = 1 ]; then
  cw=$(printf '%s' "$input" | plutil -extract context_window.context_window_size raw -o - - 2>/dev/null)
  case "$cw" in ''|*[!0-9]*) cw=null ;; esac
  new="{\"rate_limits\":$rl,\"context_window_size\":$cw}"
  file="$dir/claude-usage.json"
  old=$(cat "$file" 2>/dev/null)
  if [ "$new" != "$old" ]; then
    tmp="$file.tmp.$$"
    if printf '%s\n' "$new" > "$tmp"; then mv "$tmp" "$file"; else rm -f "$tmp"; fi
  fi
fi
prev=$(cat "$dir/claude-usage-previous-command" 2>/dev/null)
if [ -n "$prev" ]; then
  printf '%s' "$input" | /bin/sh -c "$prev"
fi
exit 0
"#;

/// Write the script into the app data folder, executable.
pub fn write_script(app_data_dir: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(app_data_dir)?;
    let path = script_path(app_data_dir);
    std::fs::write(&path, SCRIPT)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(path)
}

// ---- Set up / Remove ----

/// The `statusLine.command` that runs our script: the path single-quoted for
/// `sh`, so a folder with spaces ("Application Support") works.
fn script_command(app_data_dir: &Path) -> String {
    let p = script_path(app_data_dir).to_string_lossy().replace('\'', r"'\''");
    format!("'{p}'")
}

fn read_settings(path: &Path) -> Result<Map<String, Value>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(Map::new()),
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(m)) => Ok(m),
            Ok(_) => Err(format!("{} is not a JSON object", path.display())),
            Err(e) => Err(format!("Couldn't read {}: {e}", path.display())),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(format!("Couldn't read {}: {e}", path.display())),
    }
}

/// Write the settings through any symlink (dotfile setups), to a temp file
/// first so a crash can't leave half a file.
fn write_settings(path: &Path, settings: &Map<String, Value>) -> Result<(), String> {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut text = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    text.push('\n');
    let tmp = target.with_extension("json.jait-tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("Couldn't write {}: {e}", tmp.display()))?;
    if let Ok(meta) = std::fs::metadata(&target) {
        let _ = std::fs::set_permissions(&tmp, meta.permissions());
    }
    std::fs::rename(&tmp, &target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Couldn't write {}: {e}", target.display())
    })
}

fn status_line_command(settings: &Map<String, Value>) -> Option<&str> {
    settings.get("statusLine")?.get("command")?.as_str()
}

/// Whether Claude's settings run our script as the status line and the script
/// exists. A missing settings file means not set up.
pub fn is_set_up(claude_settings: &Path, app_data_dir: &Path) -> bool {
    script_path(app_data_dir).is_file()
        && read_settings(claude_settings)
            .map(|s| status_line_command(&s) == Some(script_command(app_data_dir).as_str()))
            .unwrap_or(false)
}

fn backup_path(settings: &Path) -> PathBuf {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut name = settings.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(format!(".jait-backup-{stamp}"));
    settings.with_file_name(name)
}

/// Set up Usage: back up the Claude settings file (next to it), record its
/// current `statusLine` so the script chains it and Remove can restore it,
/// write the script, and set the script as the global `statusLine` command.
/// All other keys are left as they were. Does nothing when already set up.
/// `claude_settings` is a parameter so tests never touch the real
/// `~/.claude/settings.json`.
pub fn set_up(claude_settings: &Path, app_data_dir: &Path) -> Result<(), String> {
    let mut settings = read_settings(claude_settings)?;
    let command = script_command(app_data_dir);
    if status_line_command(&settings) == Some(command.as_str()) && script_path(app_data_dir).is_file() {
        return Ok(());
    }
    if claude_settings.exists() {
        std::fs::copy(claude_settings, backup_path(claude_settings))
            .map_err(|e| format!("Couldn't back up {}: {e}", claude_settings.display()))?;
    }

    let previous = settings.get("statusLine").cloned();
    // Another run's record is kept if the previous setting is already ours
    // (script deleted by hand): never record our own command as "previous".
    let previous = previous.filter(|p| p.get("command").and_then(|c| c.as_str()) != Some(command.as_str()));
    let chained = previous
        .as_ref()
        .filter(|p| p.get("type").and_then(|t| t.as_str()).unwrap_or("command") == "command")
        .and_then(|p| p.get("command"))
        .and_then(|c| c.as_str())
        .unwrap_or("")
        .to_string();

    std::fs::create_dir_all(app_data_dir).map_err(|e| e.to_string())?;
    let record = json!({ "previous_status_line": previous });
    std::fs::write(app_data_dir.join(SETUP_RECORD_FILE_NAME), record.to_string()).map_err(|e| e.to_string())?;
    std::fs::write(app_data_dir.join(PREVIOUS_COMMAND_FILE_NAME), chained).map_err(|e| e.to_string())?;
    write_script(app_data_dir).map_err(|e| format!("Couldn't write the Usage script: {e}"))?;

    settings.insert("statusLine".into(), json!({ "type": "command", "command": command }));
    write_settings(claude_settings, &settings)
}

/// Remove Usage: put back the `statusLine` Set up recorded exactly (or drop
/// the key if there was none) and delete the script. A `statusLine` that is no
/// longer ours (the user changed it since) is left alone. The Usage file and
/// the settings backup stay.
pub fn remove(claude_settings: &Path, app_data_dir: &Path) -> Result<(), String> {
    let record_path = app_data_dir.join(SETUP_RECORD_FILE_NAME);
    let previous: Option<Value> = std::fs::read_to_string(&record_path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("previous_status_line").cloned())
        .filter(|v| !v.is_null());

    if claude_settings.exists() {
        let mut settings = read_settings(claude_settings)?;
        if status_line_command(&settings) == Some(script_command(app_data_dir).as_str()) {
            match previous {
                Some(p) => {
                    settings.insert("statusLine".into(), p);
                }
                None => {
                    settings.shift_remove("statusLine");
                }
            }
            write_settings(claude_settings, &settings)?;
        }
    }

    for name in [SCRIPT_FILE_NAME, PREVIOUS_COMMAND_FILE_NAME, SETUP_RECORD_FILE_NAME] {
        match std::fs::remove_file(app_data_dir.join(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Couldn't delete {name}: {e}")),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU32, Ordering};

    fn scratch() -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "jait-usage-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Run the script with `input` on stdin; returns its stdout.
    fn run_script(dir: &Path, input: &str) -> String {
        let mut child = Command::new("/bin/sh")
            .arg(script_path(dir))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    }

    const STATUS: &str = r#"{"model":{"id":"x"},"context_window":{"context_window_size":200000},
        "rate_limits":{"five_hour":{"used_percentage":12.5,"resets_at":1765000000},
        "seven_day":{"used_percentage":3,"resets_at":1765500000}}}"#;

    #[test]
    fn the_script_writes_the_usage_file_once_per_change() {
        let dir = scratch();
        write_script(&dir).unwrap();
        run_script(&dir, STATUS);
        let r = read_usage_file(&dir).unwrap();
        assert!(r.has_plan_usage);
        assert_eq!(r.five_hour, Some(UsageWindow { used_percentage: 12.5, resets_at: Some(1765000000) }));
        assert_eq!(r.seven_day, Some(UsageWindow { used_percentage: 3.0, resets_at: Some(1765500000) }));
        assert_eq!(r.context_window_size, Some(200000));
        // Nothing but the script and the Usage file appear.
        let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, [SCRIPT_FILE_NAME, USAGE_FILE_NAME]);

        let before = std::fs::metadata(usage_file_path(&dir)).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        // Same rate_limits (other fields differ): the file is untouched.
        run_script(&dir, &STATUS.replace("\"x\"", "\"y\""));
        assert_eq!(std::fs::metadata(usage_file_path(&dir)).unwrap().modified().unwrap(), before);

        run_script(&dir, &STATUS.replace("12.5", "40"));
        assert_eq!(read_usage_file(&dir).unwrap().five_hour.unwrap().used_percentage, 40.0);
    }

    #[test]
    fn missing_rate_limits_writes_a_no_plan_usage_reading() {
        let dir = scratch();
        write_script(&dir).unwrap();
        run_script(&dir, r#"{"model":{"id":"x"}}"#);
        let r = read_usage_file(&dir).unwrap();
        assert!(!r.has_plan_usage);
        assert_eq!(r.five_hour, None);
        assert_eq!(r.context_window_size, None);
    }

    #[test]
    fn garbage_input_leaves_the_usage_file_alone() {
        let dir = scratch();
        write_script(&dir).unwrap();
        run_script(&dir, STATUS);
        let before = std::fs::read_to_string(usage_file_path(&dir)).unwrap();
        run_script(&dir, "not json");
        assert_eq!(std::fs::read_to_string(usage_file_path(&dir)).unwrap(), before);
    }

    #[test]
    fn the_script_prints_the_previous_commands_output_or_nothing() {
        let dir = scratch();
        write_script(&dir).unwrap();
        assert_eq!(run_script(&dir, STATUS), "");
        // The previous command gets the same JSON on stdin.
        std::fs::write(
            dir.join(PREVIOUS_COMMAND_FILE_NAME),
            "printf 'bar:'; plutil -extract model.id raw -o - -",
        )
        .unwrap();
        assert_eq!(run_script(&dir, STATUS).trim_end(), "bar:x");
    }

    #[test]
    fn the_script_works_from_a_folder_with_spaces() {
        let dir = scratch().join("Application Support");
        write_script(&dir).unwrap();
        run_script(&dir, STATUS);
        assert!(read_usage_file(&dir).unwrap().has_plan_usage);
    }

    #[test]
    fn the_script_never_touches_credentials_or_anthropic() {
        for banned in ["security", "Keychain", ".key", "curl", "anthropic", "claude "] {
            assert!(!SCRIPT.contains(banned), "script mentions {banned}");
        }
    }

    #[test]
    fn parse_is_tolerant() {
        assert_eq!(parse_usage_file("nope"), None);
        assert_eq!(parse_usage_file("[]"), None);
        let r = parse_usage_file(r#"{"rate_limits":{"five_hour":{"used_percentage":1},"extra":1}}"#).unwrap();
        assert!(r.has_plan_usage);
        assert_eq!(r.five_hour.unwrap().resets_at, None);
        assert_eq!(r.seven_day, None);
    }

    // ---- Set up / Remove ----

    fn settings_with(dir: &Path, text: &str) -> PathBuf {
        let p = dir.join("settings.json");
        std::fs::write(&p, text).unwrap();
        p
    }

    fn json_of(p: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    const ORIGINAL: &str = r#"{
  "zeta": {"nested": [1, 2.5, "three"]},
  "model": "opus",
  "statusLine": {"type": "command", "command": "echo hi", "padding": 2},
  "alpha": true
}"#;

    #[test]
    fn set_up_backs_up_chains_and_preserves_other_keys() {
        let dir = scratch();
        let app = dir.join("app");
        let settings = settings_with(&dir, ORIGINAL);
        assert!(!is_set_up(&settings, &app));
        set_up(&settings, &app).unwrap();
        assert!(is_set_up(&settings, &app));

        let backups: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("settings.json.jait-backup-"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(std::fs::read_to_string(&backups[0]).unwrap(), ORIGINAL);

        let after = json_of(&settings);
        let orig: Value = serde_json::from_str(ORIGINAL).unwrap();
        for k in ["zeta", "model", "alpha"] {
            assert_eq!(after[k], orig[k]);
        }
        let keys: Vec<_> = after.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["zeta", "model", "statusLine", "alpha"]);
        assert_eq!(after["statusLine"]["type"], "command");
        assert_eq!(after["statusLine"]["command"], script_command(&app));

        // The old command keeps working: the script chains it.
        assert_eq!(std::fs::read_to_string(app.join(PREVIOUS_COMMAND_FILE_NAME)).unwrap(), "echo hi");
        assert_eq!(run_script(&app, STATUS).trim(), "hi");
    }

    #[test]
    fn set_up_twice_changes_nothing_more() {
        let dir = scratch();
        let app = dir.join("app");
        let settings = settings_with(&dir, ORIGINAL);
        set_up(&settings, &app).unwrap();
        let once = std::fs::read_to_string(&settings).unwrap();
        set_up(&settings, &app).unwrap();
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), once);
        remove(&settings, &app).unwrap();
        assert_eq!(json_of(&settings), serde_json::from_str::<Value>(ORIGINAL).unwrap());
    }

    #[test]
    fn remove_restores_the_previous_status_line_and_deletes_the_script() {
        let dir = scratch();
        let app = dir.join("app");
        let settings = settings_with(&dir, ORIGINAL);
        set_up(&settings, &app).unwrap();
        remove(&settings, &app).unwrap();
        let after = json_of(&settings);
        assert_eq!(after, serde_json::from_str::<Value>(ORIGINAL).unwrap());
        let keys: Vec<_> = after.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["zeta", "model", "statusLine", "alpha"]);
        assert!(!script_path(&app).exists());
        assert!(!is_set_up(&settings, &app));
    }

    #[test]
    fn remove_without_a_previous_status_line_deletes_the_key() {
        let dir = scratch();
        let app = dir.join("app");
        let settings = settings_with(&dir, r#"{"model": "opus"}"#);
        set_up(&settings, &app).unwrap();
        assert_eq!(std::fs::read_to_string(app.join(PREVIOUS_COMMAND_FILE_NAME)).unwrap(), "");
        assert_eq!(run_script(&app, STATUS), "");
        remove(&settings, &app).unwrap();
        assert_eq!(json_of(&settings), json!({"model": "opus"}));
        assert!(!script_path(&app).exists());
    }

    #[test]
    fn set_up_creates_a_missing_settings_file_and_remove_empties_it() {
        let dir = scratch();
        let app = dir.join("app");
        let settings = dir.join("settings.json");
        set_up(&settings, &app).unwrap();
        assert!(is_set_up(&settings, &app));
        remove(&settings, &app).unwrap();
        assert_eq!(json_of(&settings), json!({}));
    }

    #[test]
    fn remove_leaves_a_status_line_the_user_changed_since() {
        let dir = scratch();
        let app = dir.join("app");
        let settings = settings_with(&dir, ORIGINAL);
        set_up(&settings, &app).unwrap();
        let mut s = read_settings(&settings).unwrap();
        s.insert("statusLine".into(), json!({"type": "command", "command": "mine"}));
        write_settings(&settings, &s).unwrap();
        remove(&settings, &app).unwrap();
        assert_eq!(json_of(&settings)["statusLine"]["command"], "mine");
        assert!(!script_path(&app).exists());
    }

    #[test]
    fn unreadable_settings_are_never_overwritten() {
        let dir = scratch();
        let app = dir.join("app");
        let settings = settings_with(&dir, "{ not json");
        assert!(set_up(&settings, &app).is_err());
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), "{ not json");
        assert!(!script_path(&app).exists());
    }

    #[test]
    fn a_symlinked_settings_file_keeps_its_link() {
        let dir = scratch();
        let app = dir.join("app");
        let real = dir.join("dotfiles-settings.json");
        std::fs::write(&real, ORIGINAL).unwrap();
        let link = dir.join("settings.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        set_up(&link, &app).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(json_of(&real)["statusLine"]["command"], script_command(&app));
    }
}
