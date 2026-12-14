//! Where sessions come from.
//!
//! Claude Code keeps `jobs/<id>/state.json` for each background session. Reading
//! those is near instant, but the format is not a documented interface, so the
//! slower `claude agents --json` fills in whatever the files do not provide.

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{env, fs, thread};

use serde::Deserialize;

use crate::config::home;

const FILE_INTERVAL: Duration = Duration::from_millis(500);
const CLI_INTERVAL: Duration = Duration::from_secs(5);
const PREVIEW_INTERVAL: Duration = Duration::from_millis(700);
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
    /// The conversation file, when the job records it.
    pub transcript: Option<PathBuf>,
    /// Looks the conversation file up when `transcript` is not known.
    pub session_id: Option<String>,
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
    /// A docked session drew something.
    Redraw,
    Files(Vec<Session>),
    Cli(Result<Vec<Session>, String>),
    Started {
        group: Option<String>,
        result: Result<String, String>,
    },
    /// The updater installed a new version (its short commit), or failed.
    Updated(Result<String, String>),
    /// The last messages of one session's conversation.
    Preview {
        key: String,
        messages: Vec<Message>,
        /// Tokens in the context at the session's last reply.
        context: Option<u64>,
    },
    Removed {
        key: String,
        name: String,
        result: Result<(), String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Role {
    User,
    Claude,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub role: Role,
    pub text: String,
}

/// How many messages the preview shows.
pub const PREVIEW_MESSAGES: usize = 5;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StateFile {
    state: String,
    cwd: String,
    tempo: Option<String>,
    name: Option<String>,
    created_at: Option<String>,
    detail: Option<String>,
    link_scan_path: Option<String>,
    in_flight: Option<InFlight>,
}

/// Work still running or queued after the turn ended.
#[derive(Deserialize)]
struct InFlight {
    #[serde(default)]
    tasks: u64,
    #[serde(default)]
    queued: u64,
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
    // A pending question or approval (multiple choice, permission) sets only the
    // tempo to "blocked"; `state` can still say "working".
    let busy = file
        .in_flight
        .as_ref()
        .is_some_and(|f| f.tasks + f.queued > 0);
    let state = match file.tempo.as_deref() {
        Some("active") => "working".to_string(),
        Some("blocked") => "blocked".to_string(),
        // "working" with an idle tempo is a reply that ended on "Next: ..." and
        // nothing is running: the turn is over but the task is not
        Some("idle") if file.state == "working" && !busy => "idle".to_string(),
        _ => file.state,
    };
    Some(Session {
        id: Some(id.into()),
        key: id.into(),
        cwd: file.cwd,
        name: file.name.unwrap_or_else(|| id.into()),
        state,
        interactive: false,
        created: file.created_at.unwrap_or_default(),
        started: 0,
        active: 0,
        detail: file.detail.unwrap_or_default(),
        transcript: file.link_scan_path.map(PathBuf::from),
        session_id: None,
    })
}

fn parse_cli(json: &str) -> Result<Vec<Session>, String> {
    let entries: Vec<CliSession> = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(entries
        .into_iter()
        .filter_map(|e| {
            let key =
                e.id.clone()
                    .or(e.session_id.clone())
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
                transcript: None,
                session_id: e.session_id,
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
pub fn start(dir: &str, name: &str, task: &str) -> Result<String, String> {
    let out = claude(&["--bg", "--name", name, "--", task], Some(dir))?;
    // command hints follow the id
    Ok(plain(&out).split(' ').take(3).collect::<Vec<_>>().join(" "))
}

/// Removes a background session with `claude rm`, which keeps the conversation and
/// refuses when a worktree still holds work that is not pushed. Never forced.
pub fn remove(id: &str) -> Result<(), String> {
    claude(&["rm", id], None).map(|_| ())
}

/// Texts Claude Code writes into the conversation for itself, not for people.
const MACHINE_TEXT: &[&str] = &[
    "<local-command-",
    "<command-",
    "<system-reminder",
    "<task-notification",
    "<bash-",
    "<user-prompt-submit-hook",
];

/// One conversation message, or `None` for everything else in the file: tool calls
/// and results, thinking, attachments, bookkeeping and Claude Code's own notices.
fn parse_message(line: &[u8]) -> Option<Message> {
    let entry: serde_json::Value = serde_json::from_slice(line).ok()?;
    if entry["isSidechain"] == true || entry["isMeta"] == true {
        return None;
    }
    let role = match entry["type"].as_str()? {
        "user" => Role::User,
        "assistant" => Role::Claude,
        _ => return None,
    };
    let text = match &entry["message"]["content"] {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Array(parts) => parts
            .iter()
            .filter(|part| part["type"] == "text")
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    let text = text.trim();
    if text.is_empty() || MACHINE_TEXT.iter().any(|prefix| text.starts_with(prefix)) {
        return None;
    }
    Some(Message {
        role,
        text: text.into(),
    })
}

/// The last `count` messages of a conversation file, oldest first. Only the end of the
/// file is read, since transcripts reach hundreds of megabytes; the window grows until
/// enough messages are in it.
pub fn recent_messages(path: &Path, count: usize) -> Vec<Message> {
    const START: u64 = 256 * 1024;
    const LIMIT: u64 = 16 * 1024 * 1024;
    let Ok(mut file) = fs::File::open(path) else {
        return Vec::new();
    };
    let len = file.metadata().map_or(0, |m| m.len());
    let mut window = START;
    loop {
        let start = len.saturating_sub(window);
        let mut bytes = Vec::new();
        if file.seek(SeekFrom::Start(start)).is_err() || file.read_to_end(&mut bytes).is_err() {
            return Vec::new();
        }
        // a window that begins mid-line drops that partial first line
        let text = if start > 0 {
            bytes.splitn(2, |b| *b == b'\n').nth(1).unwrap_or_default()
        } else {
            &bytes[..]
        };
        let mut found: Vec<Message> = text
            .split(|b| *b == b'\n')
            .rev()
            .filter_map(parse_message)
            .take(count)
            .collect();
        if found.len() == count || start == 0 || window >= LIMIT {
            found.reverse();
            return found;
        }
        window *= 4;
    }
}

/// Tokens the session's context held at its last reply: the newest assistant entry's
/// usage in the last 256 KiB of the conversation file.
pub fn context_tokens(path: &Path) -> Option<u64> {
    let mut file = fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(256 * 1024)))
        .ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    bytes.split(|b| *b == b'\n').rev().find_map(|line| {
        let usage = &serde_json::from_slice::<serde_json::Value>(line).ok()?["message"]["usage"];
        let sum: u64 = [
            "input_tokens",
            "cache_creation_input_tokens",
            "cache_read_input_tokens",
        ]
        .iter()
        .filter_map(|k| usage[k].as_u64())
        .sum();
        (sum > 0).then_some(sum)
    })
}

/// Plan usage windows from `~/.claude/usage.json`, which the status line keeps current:
/// `{window: [resets_at, used_percentage]}`. A window that already reset is dropped.
pub fn plan_usage(now_secs: u64) -> Vec<(&'static str, u64, f64)> {
    let text = fs::read_to_string(claude_dir().join("usage.json")).unwrap_or_default();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    [("five_hour", "5h"), ("seven_day", "7d")]
        .into_iter()
        .filter_map(|(key, name)| {
            let (reset, used) = (json[key][0].as_u64()?, json[key][1].as_f64()?);
            (reset > now_secs).then_some((name, reset, used))
        })
        .collect()
}

/// Which conversation to show.
#[derive(Clone, PartialEq)]
pub struct PreviewJob {
    pub key: String,
    pub transcript: Option<PathBuf>,
    pub session_id: Option<String>,
}

impl PreviewJob {
    fn path(&self) -> Option<PathBuf> {
        if let Some(path) = &self.transcript {
            return Some(path.clone());
        }
        let name = format!("{}.jsonl", self.session_id.as_ref()?);
        let projects = claude_dir().join("projects");
        fs::read_dir(projects)
            .ok()?
            .flatten()
            .map(|dir| dir.path().join(&name))
            .find(|path| path.is_file())
    }
}

fn claude_dir() -> PathBuf {
    env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(&home()).join(".claude"))
}

/// Keeps the preview of the wanted session current: reads it when it is asked for and
/// again whenever its file changes. `None` means nothing is selected.
pub fn watch_preview(jobs: Receiver<Option<PreviewJob>>, tx: Sender<Msg>) {
    thread::spawn(move || {
        let mut job: Option<PreviewJob> = None;
        let mut seen: Option<Option<(SystemTime, u64)>> = None;
        loop {
            match jobs.recv_timeout(PREVIEW_INTERVAL) {
                Ok(next) => {
                    job = next;
                    seen = None;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let Some(job) = &job else { continue };
            let path = job.path();
            let stamp = path
                .as_ref()
                .and_then(|p| fs::metadata(p).ok())
                .and_then(|m| Some((m.modified().ok()?, m.len())));
            if seen == Some(stamp) {
                continue;
            }
            seen = Some(stamp);
            let messages = match (&path, stamp) {
                (Some(path), Some(_)) => recent_messages(path, PREVIEW_MESSAGES),
                _ => Vec::new(),
            };
            let key = job.key.clone();
            let context = path.as_deref().and_then(context_tokens);
            let msg = Msg::Preview {
                key,
                messages,
                context,
            };
            if tx.send(msg).is_err() {
                return;
            }
        }
    });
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
    fn context_is_the_newest_usage_in_the_conversation() {
        let path = std::env::temp_dir().join(format!("cpm-ctx-{}.jsonl", std::process::id()));
        let line = |n: u64| {
            format!(
                r#"{{"message":{{"usage":{{"input_tokens":1,"cache_creation_input_tokens":{n},"cache_read_input_tokens":{n},"output_tokens":9}}}}}}"#
            )
        };
        fs::write(
            &path,
            format!("{}\n{}\n{{\"type\":\"user\"}}\n", line(10), line(100)),
        )
        .unwrap();
        assert_eq!(context_tokens(&path), Some(201));
        fs::write(&path, "{\"type\":\"user\"}\n").unwrap();
        assert_eq!(context_tokens(&path), None);
        let _ = fs::remove_file(&path);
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
        // a pending question: the verdict says working, the tempo says it waits
        let asking = r#"{"state":"working","tempo":"blocked","needs":"pick one","cwd":"/p"}"#;
        assert_eq!(parse_state("id", asking).unwrap().state, "blocked");
        // a finished reply that only suggests a next step is idle, not working ...
        let next = r#"{"state":"working","tempo":"idle","cwd":"/p"}"#;
        assert_eq!(parse_state("id", next).unwrap().state, "idle");
        // ... unless a task or queued prompt is still in flight
        let tasks = r#"{"state":"working","tempo":"idle","cwd":"/p","inFlight":{"tasks":1,"queued":0,"kinds":[]}}"#;
        assert_eq!(parse_state("id", tasks).unwrap().state, "working");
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

    fn user(text: &str) -> String {
        serde_json::json!({"type":"user","message":{"role":"user","content":text}}).to_string()
    }

    fn claude_says(text: &str) -> String {
        serde_json::json!({"type":"assistant","message":{"role":"assistant",
            "content":[{"type":"thinking","thinking":"hm"},{"type":"text","text":text},
                       {"type":"tool_use","name":"Bash"}]}})
        .to_string()
    }

    #[test]
    fn keeps_conversation_messages_and_drops_everything_else() {
        let kept = |line: &str| parse_message(line.as_bytes());
        assert_eq!(
            kept(&user("  hello  ")),
            Some(Message {
                role: Role::User,
                text: "hello".into()
            })
        );
        let reply = kept(&claude_says("done!")).unwrap();
        assert_eq!((reply.role, reply.text.as_str()), (Role::Claude, "done!"));

        let result =
            r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"x"}]}}"#;
        let thinking =
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"x"}]}}"#;
        let meta = r#"{"type":"user","isMeta":true,"message":{"content":"x"}}"#;
        let side = r#"{"type":"user","isSidechain":true,"message":{"content":"x"}}"#;
        let notice =
            user("<local-command-caveat>Caveat: the messages below</local-command-caveat>");
        let command = user("<command-name>/clear</command-name>");
        for noise in [
            result,
            thinking,
            meta,
            side,
            &notice,
            &command,
            r#"{"type":"attachment"}"#,
            r#"{"type":"mode","mode":"auto"}"#,
            "not json",
            "",
            r#"{"type":"user","message":{"content":"   "}}"#,
        ] {
            assert_eq!(kept(noise), None, "{noise}");
        }
    }

    #[test]
    fn reads_the_last_messages_even_far_from_the_end_of_a_big_file() {
        let dir = env::temp_dir().join(format!("cp-msgs-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.jsonl");
        let mut lines: Vec<String> = (0..8).map(|i| user(&format!("message {i}"))).collect();
        // enough tool traffic after them to push the messages out of the first window
        let filler = r#"{"type":"user","message":{"content":[{"type":"tool_result","content":""#
            .to_string()
            + &"x".repeat(20_000)
            + r#""}]}}"#;
        lines.extend(std::iter::repeat_n(filler, 40));
        lines.push(claude_says("the very last one"));
        lines.push(r#"{"type":"user","mess"#.into()); // half-written line at the end
        fs::write(&path, lines.join("\n")).unwrap();

        let found = recent_messages(&path, 5);
        let texts: Vec<&str> = found.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "message 4",
                "message 5",
                "message 6",
                "message 7",
                "the very last one"
            ]
        );
        assert_eq!(recent_messages(&dir.join("missing.jsonl"), 5), []);
        let few = dir.join("few.jsonl");
        fs::write(&few, user("only one")).unwrap();
        assert_eq!(recent_messages(&few, 5).len(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn strips_colour_codes() {
        assert_eq!(
            plain("\x1b[2mbackgrounded\x1b[0m ·\n id"),
            "backgrounded · id"
        );
    }
}
