//! Where sessions come from.
//!
//! Claude Code keeps `jobs/<id>/state.json` for each background session. Reading
//! those is near instant, but the format is not a documented interface, so the
//! slower `claude agents --json` fills in whatever the files do not provide.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{env, fs, thread};

use serde::Deserialize;

use crate::config::home;

const FILE_INTERVAL: Duration = Duration::from_millis(500);
const CLI_INTERVAL: Duration = Duration::from_secs(5);
/// Claude's prompt cache lives about five minutes after the last request.
const WARM_MS: u64 = 5 * 60 * 1000;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Session {
    /// What `claude attach` takes. Interactive sessions have none.
    pub id: Option<String>,
    pub key: String,
    pub cwd: String,
    pub name: String,
    pub state: String,
    pub interactive: bool,
    /// Creation time for sorting: files give a timestamp string, the CLI milliseconds.
    pub created: String,
    pub started: u64,
    /// Last activity in unix milliseconds; 0 when unknown.
    pub active: u64,
    /// What the session is about or last said, for the preview.
    pub detail: String,
}

impl Session {
    /// Working, or used recently enough that its context is still cached.
    pub fn warm(&self, now_ms: u64) -> bool {
        self.state == "working" || (self.active > 0 && now_ms.saturating_sub(self.active) < WARM_MS)
    }
}

/// What the dashboard calls a state; Claude's "blocked" means it waits for you.
pub fn label(state: &str) -> &str {
    if state == "blocked" {
        "needs input"
    } else {
        state
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub enum Msg {
    Files(Vec<Session>),
    Cli(Result<Vec<Session>, String>),
    Started(Result<String, String>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StateFile {
    state: String,
    cwd: String,
    tempo: Option<String>,
    name: Option<String>,
    created_at: Option<String>,
    detail: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CliSession {
    id: Option<String>,
    session_id: Option<String>,
    pid: Option<u64>,
    cwd: Option<String>,
    name: Option<String>,
    state: Option<String>,
    status: Option<String>,
    kind: Option<String>,
    started_at: Option<u64>,
}

fn parse_state(id: &str, text: &str) -> Option<Session> {
    let file: StateFile = serde_json::from_str(text).ok()?;
    // `state` keeps the last turn's verdict while the next turn is already running.
    let active = file.tempo.as_deref() == Some("active");
    Some(Session {
        id: Some(id.into()),
        key: id.into(),
        cwd: file.cwd,
        name: file.name.unwrap_or_else(|| id.into()),
        state: if active { "working".into() } else { file.state },
        interactive: false,
        created: file.created_at.unwrap_or_default(),
        started: 0,
        active: 0,
        detail: file.detail.unwrap_or_default(),
    })
}

fn parse_cli(json: &str) -> Result<Vec<Session>, String> {
    let entries: Vec<CliSession> = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(entries
        .into_iter()
        .filter_map(|e| {
            let key =
                e.id.clone()
                    .or(e.session_id)
                    .or(e.pid.map(|p| p.to_string()))?;
            Some(Session {
                name: e.name.unwrap_or_else(|| key.clone()),
                state: e.state.or(e.status).unwrap_or_else(|| "?".into()),
                interactive: e.kind.as_deref() == Some("interactive"),
                cwd: e.cwd?,
                id: e.id,
                key,
                created: String::new(),
                started: e.started_at.unwrap_or(0),
                active: 0,
                detail: String::new(),
            })
        })
        .collect())
}

fn jobs_dir() -> PathBuf {
    env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(&home()).join(".claude"))
        .join("jobs")
}

/// Reads every state file. One caught mid-write keeps its previous value.
fn scan(jobs: &Path, previous: &[Session]) -> Vec<Session> {
    let Ok(entries) = fs::read_dir(jobs) else {
        return Vec::new();
    };
    let mut sessions: Vec<Session> = entries
        .flatten()
        .filter_map(|entry| {
            let id = entry.file_name().into_string().ok()?;
            let dir = entry.path();
            let text = fs::read_to_string(dir.join("state.json")).ok()?;
            let Some(mut session) = parse_state(&id, &text) else {
                return previous.iter().find(|s| s.key == id).cloned();
            };
            session.active = ["state.json", "timeline.jsonl"]
                .iter()
                .filter_map(|f| fs::metadata(dir.join(f)).and_then(|m| m.modified()).ok())
                .filter_map(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .max()
                .unwrap_or(0);
            Some(session)
        })
        .collect();
    sessions.sort_by(|a, b| a.key.cmp(&b.key));
    sessions
}

pub fn watch_files(tx: Sender<Msg>) {
    thread::spawn(move || {
        let jobs = jobs_dir();
        let mut last: Option<Vec<Session>> = None;
        loop {
            let now = scan(&jobs, last.as_deref().unwrap_or_default());
            if last.as_ref() != Some(&now) {
                if tx.send(Msg::Files(now.clone())).is_err() {
                    return;
                }
                last = Some(now);
            }
            thread::sleep(FILE_INTERVAL);
        }
    });
}

/// Runs `claude` with stdin closed so it never competes with the UI for keys.
fn claude(args: &[&str], dir: Option<&str>) -> Result<String, String> {
    let mut command = Command::new("claude");
    command.args(args).stdin(Stdio::null());
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    let out = command.output().map_err(|e| format!("claude: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if out.status.success() {
        Ok(stdout.into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        Err(plain(&format!("{stdout} {stderr}")))
    }
}

pub fn poll_cli(tx: Sender<Msg>) {
    thread::spawn(move || {
        loop {
            let result = claude(&["agents", "--json", "--all"], None).and_then(|j| parse_cli(&j));
            if tx.send(Msg::Cli(result)).is_err() {
                return;
            }
            thread::sleep(CLI_INTERVAL);
        }
    });
}

/// Starts a background session and returns the CLI's "backgrounded · <id>".
pub fn start(dir: &str, task: &str) -> Result<String, String> {
    let out = claude(&["--bg", "--", task], Some(dir))?;
    // command hints follow the id
    Ok(plain(&out).split(' ').take(3).collect::<Vec<_>>().join(" "))
}

/// One line of text without ANSI colour codes.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
        } else if chars.next() == Some('[') {
            chars.by_ref().find(char::is_ascii_alphabetic);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// File sessions win because they are fresher. The CLI adds the rest: interactive
/// sessions, or all of them should the file format change. `removed` holds ids whose
/// file disappeared, so an older CLI answer cannot bring them back.
pub fn merge(files: &[Session], cli: &[Session], removed: &HashSet<String>) -> Vec<Session> {
    let mut all = files.to_vec();
    let known: HashSet<&str> = files.iter().map(|s| s.key.as_str()).collect();
    all.extend(
        cli.iter()
            .filter(|s| !known.contains(s.key.as_str()) && !removed.contains(&s.key))
            .cloned(),
    );
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(key: &str, cwd: &str, started: u64) -> Session {
        Session {
            key: key.into(),
            cwd: cwd.into(),
            started,
            ..Default::default()
        }
    }

    #[test]
    fn warm_means_working_or_recent() {
        let mut s = session("a", "/p", 0);
        assert!(!s.warm(10 * WARM_MS));
        s.active = 10 * WARM_MS;
        assert!(s.warm(10 * WARM_MS + WARM_MS - 1));
        assert!(!s.warm(11 * WARM_MS));
        s.state = "working".into();
        assert!(s.warm(100 * WARM_MS));
        assert_eq!(label("blocked"), "needs input");
    }

    #[test]
    fn active_tempo_means_working() {
        let json = r#"{"state":"blocked","tempo":"active","cwd":"/p","name":"n","extra":1}"#;
        assert_eq!(parse_state("id", json).unwrap().state, "working");
        let idle = json.replace("active", "idle");
        assert_eq!(parse_state("id", &idle).unwrap().state, "blocked");
    }

    #[test]
    fn files_win_and_removed_sessions_stay_gone() {
        let files = [session("a", "/file", 0)];
        let cli = parse_cli(
            r#"[{"id":"a","cwd":"/cli"},{"id":"gone","cwd":"/p"},
                {"pid":7,"cwd":"/p","kind":"interactive","status":"busy"}]"#,
        )
        .unwrap();
        let all = merge(&files, &cli, &HashSet::from(["gone".to_string()]));
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].cwd, "/file");
        assert!(all[1].interactive && all[1].id.is_none() && all[1].state == "busy");
    }

    #[test]
    fn half_written_file_keeps_previous_value() {
        let jobs = env::temp_dir().join(format!("cp-scan-{}", std::process::id()));
        fs::create_dir_all(jobs.join("a")).unwrap();
        fs::create_dir_all(jobs.join("no-state")).unwrap();
        fs::write(jobs.join("a/state.json"), r#"{"state":"done","cwd":"/p"}"#).unwrap();
        let first = scan(&jobs, &[]);
        fs::write(jobs.join("a/state.json"), r#"{"state":"#).unwrap();
        assert_eq!(scan(&jobs, &first), first);
        assert_eq!(first.len(), 1);
        fs::remove_dir_all(jobs).unwrap();
    }

    #[test]
    fn strips_colour_codes() {
        assert_eq!(
            plain("\x1b[2mbackgrounded\x1b[0m ·\n id"),
            "backgrounded · id"
        );
    }
}
