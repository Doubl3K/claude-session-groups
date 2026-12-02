//! Dashboard state and what keys do to it. No terminal and no processes here.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::config::{self, Config, complete_dir, norm, short};
use crate::data::{self, Message, Msg, Session};

/// Where sessions without a group of their own are listed. Always last.
pub const UNGROUPED: &str = "Ungrouped";

pub struct Row {
    pub group: String,
    /// `None` is the group's header row.
    pub session: Option<Session>,
    /// Header rows only: how many sessions are in each state, in a fixed order.
    pub states: Vec<(String, usize)>,
}

impl Row {
    fn id(&self) -> (String, Option<String>) {
        (
            self.group.clone(),
            self.session.as_ref().map(|s| s.key.clone()),
        )
    }
}

pub enum Prompt {
    NewGroup,
    StartDir,
    Task {
        dir: String,
    },
    Move {
        key: String,
    },
    Rename {
        key: String,
    },
    Tags {
        key: String,
    },
    Describe {
        key: String,
    },
    /// Waits for `y`; any other key cancels.
    Remove {
        key: String,
        id: String,
        name: String,
    },
}

pub struct Input {
    pub prompt: Prompt,
    pub text: String,
}

#[derive(Debug, PartialEq)]
pub enum Effect {
    None,
    Quit,
    Attach(String),
    Start {
        dir: String,
        task: String,
    },
    Remove {
        id: String,
        key: String,
        name: String,
    },
}

/// How a session stopped working.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Done,
    /// Waiting for the user ("blocked" in Claude's terms).
    Input,
    Failed,
}

impl Kind {
    fn of(state: &str) -> Option<Kind> {
        match state {
            "done" => Some(Kind::Done),
            "blocked" => Some(Kind::Input),
            "failed" => Some(Kind::Failed),
            _ => None,
        }
    }
}

/// A message in the corner that fades after `TOAST_MS`.
pub struct Toast {
    pub kind: Kind,
    pub name: String,
    /// Unix milliseconds.
    pub until: u64,
}

/// A row that blinks until it is looked at or `ATTENTION_MS` have passed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Attention {
    pub kind: Kind,
    /// Unix milliseconds.
    pub until: u64,
}

pub const TOAST_MS: u64 = 5000;
pub const ATTENTION_MS: u64 = 5000;
/// Toasts on screen at once; older ones wait their turn.
pub const TOASTS_SHOWN: usize = 3;

pub struct App {
    config_path: PathBuf,
    pub config: Config,
    files: Vec<Session>,
    cli: Vec<Session>,
    removed: HashSet<String>,
    /// State of every session at the last update, to spot working -> done.
    previous: HashMap<String, String>,
    pub toasts: Vec<Toast>,
    /// Sessions whose row flashes until the cursor visits them.
    pub attention: HashMap<String, Attention>,
    /// The alert sound is due; whoever owns the audio takes it with `mem::take`.
    pub ring: bool,
    /// A newer version is installed; this one keeps running until restarted.
    pub update_ready: bool,
    /// The last messages of one session, as the preview worker last reported them.
    pub preview: Option<(String, Vec<Message>)>,
    pub listed: bool,
    pub error: String,
    pub message: String,
    pub input: Option<Input>,
    /// The key list is open; any key closes it.
    pub help: bool,
    /// The archive is shown instead of the main list.
    pub archive: bool,
    /// Selected row, remembered by identity so it survives reordering.
    cursor: Option<(String, Option<String>)>,
    pub index: usize,
}

impl App {
    pub fn new(config_path: PathBuf, config: Config) -> App {
        App {
            config_path,
            config,
            files: Vec::new(),
            cli: Vec::new(),
            removed: HashSet::new(),
            previous: HashMap::new(),
            toasts: Vec::new(),
            attention: HashMap::new(),
            ring: false,
            update_ready: false,
            preview: None,
            listed: false,
            error: String::new(),
            message: String::new(),
            input: None,
            help: false,
            archive: false,
            cursor: None,
            index: 0,
        }
    }

    pub fn receive(&mut self, msg: Msg) {
        match msg {
            Msg::Files(files) => {
                let now: HashSet<&str> = files.iter().map(|s| s.key.as_str()).collect();
                let gone = self.files.iter().filter(|s| !now.contains(s.key.as_str()));
                self.removed.extend(gone.map(|s| s.key.clone()));
                self.files = files;
                self.track();
            }
            Msg::Cli(Ok(cli)) => {
                self.cli = cli;
                self.listed = true;
                self.error.clear();
                self.track();
            }
            Msg::Cli(Err(e)) => self.error = format!("cannot list sessions: {e}"),
            Msg::Started(result) => match result {
                Ok(line) => {
                    self.message = line;
                    self.change(|c| config::set(&mut c.collapsed, UNGROUPED, false));
                }
                Err(e) => self.message = format!("start failed: {e}"),
            },
            Msg::Updated(Ok(version)) => {
                self.update_ready = true;
                self.message = format!("Update {version} installed. Restart to use it.");
                self.ring |= self.config.sound;
            }
            Msg::Updated(Err(e)) => self.message = format!("update failed: {e}"),
            Msg::Preview { key, messages } => self.preview = Some((key, messages)),
            Msg::Removed { key, name, result } => match result {
                Ok(()) => {
                    self.message = format!("Removed {name}. Its conversation is kept.");
                    self.change(|c| forget(c, &key));
                }
                Err(e) => self.message = format!("could not remove {name}: {e}"),
            },
        }
    }

    /// The group a session is listed under; one that was deleted falls back to Ungrouped.
    fn group_of(&self, key: &str) -> &str {
        self.config
            .assign
            .get(key)
            .filter(|g| self.config.groups.contains(g))
            .map_or(UNGROUPED, String::as_str)
    }

    fn archived(&self, key: &str) -> bool {
        self.config.archived.iter().any(|g| g == self.group_of(key))
    }

    /// Every session, under the names this dashboard gives them.
    fn sessions(&self) -> Vec<Session> {
        let mut all = data::merge(&self.files, &self.cli, &self.removed);
        for s in &mut all {
            if let Some(name) = self.config.names.get(&s.key) {
                s.name.clone_from(name);
            }
        }
        all
    }

    /// Alerts for each visible session that just left "working": a toast and a flashing
    /// row (`notify`), and the sound (`sound`). A session seen for the first time never
    /// alerts, so starting up stays quiet.
    fn track(&mut self) {
        let all = self.sessions();
        let now = data::now_ms();
        for s in &all {
            if s.state == "working" {
                self.attention.remove(&s.key); // it is busy again, so nothing waits
                continue;
            }
            let was_working = self.previous.get(&s.key).is_some_and(|p| p == "working");
            let Some(kind) = Kind::of(&s.state) else {
                continue;
            };
            // hidden sessions and whole archived groups are ones nobody is waiting for
            if !was_working || self.config.hidden.contains(&s.key) || self.archived(&s.key) {
                continue;
            }
            if self.config.notify {
                let until = now + ATTENTION_MS;
                self.attention
                    .insert(s.key.clone(), Attention { kind, until });
                self.toasts.push(Toast {
                    kind,
                    name: s.name.clone(),
                    until: now + TOAST_MS,
                });
            }
            self.ring |= self.config.sound;
        }
        self.previous = all.into_iter().map(|s| (s.key, s.state)).collect();
    }

    /// Drops toasts and blinking rows that ran out. True when something disappeared,
    /// so it is redrawn.
    pub fn expire(&mut self, now: u64) -> bool {
        let before = (self.toasts.len(), self.attention.len());
        self.toasts.retain(|t| t.until > now);
        self.attention.retain(|_, a| a.until > now);
        before != (self.toasts.len(), self.attention.len())
    }

    /// The mouse is over row `index`: looking at it is what a blinking row asks for.
    /// True when something stopped blinking.
    pub fn hover(&mut self, rows: &[Row], index: usize) -> bool {
        let Some(Row {
            session: Some(s), ..
        }) = rows.get(index)
        else {
            return false;
        };
        self.attention.remove(&s.key).is_some()
    }

    /// Something on screen moves by itself: a working session, a flashing row or a
    /// toast. The event loop redraws on a timer only while this holds.
    pub fn animating(&self) -> bool {
        !self.attention.is_empty()
            || !self.toasts.is_empty()
            || self.sessions().iter().any(|s| {
                // only sessions in the list on screen move
                let shown = self.archived(&s.key) == self.archive;
                s.state == "working" && shown && !self.config.hidden.contains(&s.key)
            })
    }

    /// The visible rows; also puts `index` back on the selected one.
    pub fn rows(&mut self) -> Vec<Row> {
        let mut buckets: HashMap<String, Vec<Session>> = HashMap::new();
        for s in self.sessions() {
            if self.config.hidden.contains(&s.key) {
                continue;
            }
            buckets
                .entry(self.group_of(&s.key).into())
                .or_default()
                .push(s);
        }
        // the archive shows the archived groups; the main list shows the rest
        let ungrouped = buckets
            .contains_key(UNGROUPED)
            .then(|| UNGROUPED.to_string())
            .filter(|_| !self.archive);
        let order: Vec<String> = self
            .config
            .groups
            .iter()
            .filter(|g| self.config.archived.contains(g) == self.archive)
            .cloned()
            .chain(ungrouped)
            .collect();

        let mut rows = Vec::new();
        for group in order {
            let mut members = buckets.remove(&group).unwrap_or_default();
            members.sort_by(|a, b| (&b.created, b.started).cmp(&(&a.created, a.started)));
            let mut counts = BTreeMap::new();
            for s in &members {
                *counts.entry(s.state.clone()).or_insert(0) += 1;
            }
            rows.push(Row {
                group: group.clone(),
                session: None,
                states: counts.into_iter().collect(),
            });
            if !self.config.collapsed.contains(&group) {
                rows.extend(members.into_iter().map(|s| Row {
                    group: group.clone(),
                    session: Some(s),
                    states: Vec::new(),
                }));
            }
        }
        self.index = rows
            .iter()
            .position(|r| Some(r.id()) == self.cursor)
            .unwrap_or_else(|| self.index.min(rows.len().saturating_sub(1)));
        self.cursor = rows.get(self.index).map(Row::id);
        rows
    }

    pub fn key(&mut self, key: KeyEvent) -> Effect {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            return Effect::Quit;
        }
        if self.input.is_some() {
            return self.input_key(key.code, ctrl);
        }
        if std::mem::take(&mut self.help) {
            return Effect::None;
        }
        self.message.clear();
        let rows = self.rows();
        let row = rows.get(self.index);
        // Terminals send Ctrl+H as Backspace, so both hide the session.
        let hide = key.code == KeyCode::Backspace || (ctrl && key.code == KeyCode::Char('h'));
        match key.code {
            _ if hide => {
                if let Some(Row {
                    session: Some(s), ..
                }) = row
                {
                    self.message = format!("Hidden: {}. Shift+H shows hidden sessions.", s.name);
                    self.attention.remove(&s.key);
                    self.change(|c| config::set(&mut c.hidden, &s.key, true));
                }
            }
            KeyCode::Char('H') => {
                self.message = format!("{} hidden sessions shown again.", self.config.hidden.len());
                self.change(|c| c.hidden.clear());
            }
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('q') => return Effect::Quit,
            KeyCode::Down | KeyCode::Char('j') => self.select(&rows, self.index + 1),
            KeyCode::Up | KeyCode::Char('k') => self.select(&rows, self.index.saturating_sub(1)),
            // → opens a session like Enter; on a group it only unfolds, never folds
            KeyCode::Enter | KeyCode::Right | KeyCode::Char(' ') => match row {
                Some(Row {
                    group,
                    session: None,
                    ..
                }) => {
                    let fold = !self.config.collapsed.contains(group);
                    if fold && key.code == KeyCode::Right {
                        return Effect::None; // already open
                    }
                    self.change(|c| config::set(&mut c.collapsed, group, fold));
                }
                Some(Row {
                    session: Some(s), ..
                }) => match &s.id {
                    Some(id) => {
                        self.attention.remove(&s.key);
                        return Effect::Attach(id.clone());
                    }
                    None => {
                        self.message =
                            "Interactive session: use its own terminal, or /bg it there.".into();
                    }
                },
                None => {}
            },
            // a new group or session would appear in the main list, out of sight from here
            KeyCode::Char('n' | 'c') if self.archive => {
                self.message = "This is the archive. Shift+A goes back to the main list.".into();
            }
            KeyCode::Char('A') => {
                self.archive = !self.archive;
                self.message = if self.archive {
                    "Archive. a restores the group, Shift+A or Esc goes back.".into()
                } else {
                    String::new()
                };
            }
            KeyCode::Esc if self.archive => self.archive = false,
            KeyCode::Char('a') => match row {
                Some(Row { group, .. }) if group == UNGROUPED => {
                    self.message = "Ungrouped is not a group, so it cannot be archived.".into();
                }
                Some(Row { group, .. }) => {
                    let to_archive = !self.archive;
                    self.message = if to_archive {
                        format!("Archived {group}. Shift+A shows the archive.")
                    } else {
                        format!("Restored {group} to the main list.")
                    };
                    self.change(|c| config::set(&mut c.archived, group, to_archive));
                }
                None => {}
            },
            KeyCode::Char('n') => {
                self.input = Some(Input {
                    prompt: Prompt::NewGroup,
                    text: String::new(),
                });
            }
            KeyCode::Char('c') => {
                let dir = row
                    .and_then(|r| r.session.as_ref())
                    .map_or_else(|| norm("."), |s| s.cwd.clone());
                self.input = Some(Input {
                    prompt: Prompt::StartDir,
                    text: format!("{}/", short(&dir).trim_end_matches('/')),
                });
            }
            KeyCode::Char('m') => match row {
                Some(Row {
                    session: Some(s), ..
                }) => {
                    self.input = Some(Input {
                        prompt: Prompt::Move { key: s.key.clone() },
                        text: String::new(),
                    });
                }
                _ => self.message = "Select a session to move.".into(),
            },
            KeyCode::Char(c @ ('r' | 't' | 'e' | 'd')) => match row {
                Some(Row {
                    session: Some(s), ..
                }) => {
                    let key = s.key.clone();
                    let (prompt, text) = match c {
                        'r' => (Prompt::Rename { key }, s.name.clone()),
                        't' => {
                            let tags = self.config.tags.get(&key).map(|t| t.join(", "));
                            (Prompt::Tags { key }, tags.unwrap_or_default())
                        }
                        'e' => {
                            let note = self.config.notes.get(&key).cloned();
                            (Prompt::Describe { key }, note.unwrap_or_default())
                        }
                        _ => match &s.id {
                            Some(id) => (
                                Prompt::Remove {
                                    key,
                                    id: id.clone(),
                                    name: s.name.clone(),
                                },
                                String::new(),
                            ),
                            None => {
                                self.message =
                                    "Interactive session: close it in its own terminal.".into();
                                return Effect::None;
                            }
                        },
                    };
                    self.input = Some(Input { prompt, text });
                }
                _ => self.message = "Select a session first.".into(),
            },
            KeyCode::Char(c @ ('J' | 'K')) => {
                if let Some(Row {
                    group,
                    session: None,
                    ..
                }) = row
                {
                    let archive = self.archive;
                    self.change(|cfg| {
                        let Some(i) = cfg.groups.iter().position(|g| g == group) else {
                            return;
                        };
                        // the neighbours that are on screen: groups of the other list
                        // sit in between, out of sight, and must not eat a key press
                        let shown: Vec<usize> = (0..cfg.groups.len())
                            .filter(|&j| cfg.archived.contains(&cfg.groups[j]) == archive)
                            .collect();
                        let Some(at) = shown.iter().position(|&j| j == i) else {
                            return;
                        };
                        let next = if c == 'K' {
                            at.checked_sub(1)
                        } else {
                            Some(at + 1)
                        };
                        if let Some(&to) = next.and_then(|n| shown.get(n)) {
                            cfg.groups.swap(i, to);
                        }
                    });
                } else {
                    self.message = "Select a group header to reorder it.".into();
                }
            }
            KeyCode::Char('x') => match row {
                Some(Row {
                    group,
                    session: None,
                    ..
                }) if group != UNGROUPED => {
                    self.change(|c| {
                        c.groups.retain(|g| g != group);
                        c.assign.retain(|_, g| g != group);
                        config::set(&mut c.collapsed, group, false);
                        config::set(&mut c.archived, group, false);
                    });
                }
                _ => self.message = "x deletes the selected group; its sessions stay.".into(),
            },
            KeyCode::Char('N') => {
                self.message = format!("Notifications {}.", on_off(!self.config.notify));
                self.change(|c| c.notify = !c.notify);
            }
            KeyCode::Char('S') => {
                self.message = format!("Sound {}.", on_off(!self.config.sound));
                self.change(|c| c.sound = !c.sound);
            }
            KeyCode::Char('U') => {
                self.message = format!("Auto-update {}.", on_off(!self.config.auto_update));
                self.change(|c| c.auto_update = !c.auto_update);
            }
            _ => {}
        }
        Effect::None
    }

    /// Pasted text only ever goes into a prompt, so it cannot trigger commands.
    pub fn paste(&mut self, text: &str) {
        if let Some(input) = &mut self.input {
            let line = text.trim_end().replace(['\r', '\n', '\t'], " ");
            input.text.extend(line.chars().filter(|c| !c.is_control()));
        }
    }

    // shortcut: edits at the end of the line only; add a cursor if long tasks hurt
    fn input_key(&mut self, code: KeyCode, ctrl: bool) -> Effect {
        if let Some(Input {
            prompt: Prompt::Remove { .. },
            ..
        }) = &self.input
        {
            // a question, not a text field: y confirms, anything else cancels
            if code == KeyCode::Char('y') && !ctrl {
                return self.submit();
            }
            self.input = None;
            return Effect::None;
        }
        let Some(input) = &mut self.input else {
            return Effect::None;
        };
        match code {
            KeyCode::Esc => self.input = None,
            KeyCode::Enter => return self.submit(),
            KeyCode::Backspace => {
                input.text.pop();
            }
            KeyCode::Char('u') if ctrl => input.text.clear(),
            KeyCode::Tab => match input.prompt {
                Prompt::StartDir => input.text = complete_dir(&input.text),
                Prompt::Move { .. } => {
                    input.text = complete_group(&input.text, &self.config.groups)
                }
                _ => {}
            },
            KeyCode::Char(c) if !ctrl => input.text.push(c),
            _ => {}
        }
        Effect::None
    }

    fn submit(&mut self) -> Effect {
        let Some(Input { prompt, text }) = self.input.take() else {
            return Effect::None;
        };
        let text = text.trim();
        // These take an empty text too: it clears the name, the tags or the description.
        let prompt = match prompt {
            Prompt::Remove { key, id, name } => return Effect::Remove { id, key, name },
            Prompt::Rename { key } => {
                self.change(|c| match text {
                    "" => drop(c.names.remove(&key)),
                    _ => drop(c.names.insert(key.clone(), cap(text, NAME_CHARS))),
                });
                return Effect::None;
            }
            Prompt::Tags { key } => {
                let tags = parse_tags(text);
                self.change(|c| match tags.is_empty() {
                    true => drop(c.tags.remove(&key)),
                    false => drop(c.tags.insert(key.clone(), tags.clone())),
                });
                return Effect::None;
            }
            Prompt::Describe { key } => {
                self.change(|c| match text {
                    "" => drop(c.notes.remove(&key)),
                    _ => drop(c.notes.insert(key.clone(), cap(text, NOTE_CHARS))),
                });
                return Effect::None;
            }
            other => other,
        };
        if text.is_empty() {
            return Effect::None;
        }
        match prompt {
            Prompt::Task { dir } => {
                self.message = "Starting…".into();
                return Effect::Start {
                    dir,
                    task: text.into(),
                };
            }
            Prompt::NewGroup => {
                if text == UNGROUPED || self.config.groups.iter().any(|g| g == text) {
                    self.message = format!("{text} already exists.");
                } else {
                    self.change(|c| c.groups.push(text.to_string()));
                    self.cursor = Some((text.to_string(), None));
                }
            }
            Prompt::Move { key } => {
                let group = text.to_string();
                self.change(|c| {
                    if group == UNGROUPED {
                        c.assign.remove(&key);
                    } else {
                        if !c.groups.contains(&group) {
                            c.groups.push(group.clone());
                        }
                        c.assign.insert(key.clone(), group.clone());
                        config::set(&mut c.collapsed, &group, false);
                    }
                });
                self.cursor = Some((group, Some(key)));
            }
            Prompt::StartDir => {
                let dir = norm(text);
                if Path::new(&dir).is_dir() {
                    self.input = Some(Input {
                        prompt: Prompt::Task { dir },
                        text: String::new(),
                    });
                } else {
                    self.message = format!("not a directory: {dir}");
                }
            }
            // handled above
            Prompt::Remove { .. }
            | Prompt::Rename { .. }
            | Prompt::Tags { .. }
            | Prompt::Describe { .. } => {}
        }
        Effect::None
    }

    fn select(&mut self, rows: &[Row], index: usize) {
        if let Some(row) = rows.get(index) {
            self.index = index;
            self.cursor = Some(row.id());
            // looking at a row is what a flashing row asks for
            if let Some(s) = &row.session {
                self.attention.remove(&s.key);
            }
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut Config)) {
        match config::update(&self.config_path, change) {
            Ok(config) => self.config = config,
            Err(e) => self.message = format!("config not saved: {e}"),
        }
    }
}

const NAME_CHARS: usize = 80;
const NOTE_CHARS: usize = 400;
const TAGS_MAX: usize = 10;
const TAG_CHARS: usize = 24;

fn cap(text: &str, chars: usize) -> String {
    text.chars().take(chars).collect()
}

/// Tags typed as `bug, #urgent  twitch`: split on commas and spaces, `#` dropped,
/// lower-cased, duplicates and empty ones removed, and kept to a sensible size.
fn parse_tags(text: &str) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for word in text.split(|c: char| c == ',' || c.is_whitespace()) {
        let tag = cap(&word.trim_start_matches('#').to_lowercase(), TAG_CHARS);
        if !tag.is_empty() && !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    tags.truncate(TAGS_MAX);
    tags
}

/// Drops everything the dashboard keeps about a session that no longer exists.
fn forget(config: &mut Config, key: &str) {
    config.assign.remove(key);
    config.names.remove(key);
    config.tags.remove(key);
    config.notes.remove(key);
    config::set(&mut config.hidden, key, false);
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// Tab completion for group names: extends `text` as far as all matches agree.
fn complete_group(text: &str, groups: &[String]) -> String {
    let mut names = groups
        .iter()
        .map(String::as_str)
        .chain([UNGROUPED])
        .filter(|g| g.starts_with(text));
    let Some(first) = names.next() else {
        return text.into();
    };
    names.fold(first.to_string(), |common, name| {
        common
            .chars()
            .zip(name.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a)
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(app: &mut App, code: KeyCode) -> Effect {
        app.key(KeyEvent::from(code))
    }

    fn chr(app: &mut App, c: char) -> Effect {
        press(app, KeyCode::Char(c))
    }

    fn session(key: &str, state: &str) -> Session {
        Session {
            id: Some(key.into()),
            key: key.into(),
            name: format!("name-{key}"),
            cwd: "/same".into(),
            state: state.into(),
            ..Default::default()
        }
    }

    fn app(name: &str, sessions: Vec<Session>) -> (App, PathBuf) {
        let dir = std::env::temp_dir().join(format!("cp-app-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(dir.join("config.json"), Config::default());
        app.receive(Msg::Files(sessions));
        (app, dir)
    }

    fn layout(app: &mut App) -> Vec<String> {
        let rows = app.rows();
        rows.iter()
            .map(|r| match &r.session {
                Some(s) => s.key.clone(),
                None => format!("[{}]", r.group),
            })
            .collect()
    }

    fn move_to(app: &mut App, group: &str) {
        chr(app, 'm');
        app.paste(group);
        press(app, KeyCode::Enter);
    }

    #[test]
    fn fold_attach_and_start() {
        let (mut app, dir) = app("flow", vec![session("abc", "done")]);
        app.files[0].cwd = dir.to_string_lossy().into_owned();

        press(&mut app, KeyCode::Enter);
        assert_eq!(layout(&mut app), ["[Ungrouped]"], "collapsed");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Down);
        assert_eq!(
            press(&mut app, KeyCode::Enter),
            Effect::Attach("abc".into())
        );

        app.paste("qx\n");
        assert!(app.input.is_none());

        chr(&mut app, 'c');
        press(&mut app, KeyCode::Enter);
        app.paste("fix\nthe bug\n");
        assert_eq!(
            press(&mut app, KeyCode::Enter),
            Effect::Start {
                dir: dir.to_string_lossy().into_owned(),
                task: "fix the bug".into()
            }
        );

        // a removed session must not come back from an older CLI answer
        let stale = app.files.clone();
        app.receive(Msg::Cli(Ok(stale)));
        app.receive(Msg::Files(Vec::new()));
        assert!(layout(&mut app).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn move_reorder_delete_groups() {
        let (mut app, dir) = app("groups", vec![session("a", "done"), session("b", "done")]);
        assert_eq!(layout(&mut app), ["[Ungrouped]", "a", "b"]);

        press(&mut app, KeyCode::Down); // a
        move_to(&mut app, "Work");
        assert_eq!(layout(&mut app), ["[Work]", "a", "[Ungrouped]", "b"]);
        assert_eq!(app.index, 1, "the cursor follows the moved session");

        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down); // b
        move_to(&mut app, "Play");
        assert_eq!(layout(&mut app), ["[Work]", "a", "[Play]", "b"]);

        press(&mut app, KeyCode::Up); // Play header
        chr(&mut app, 'K');
        assert_eq!(layout(&mut app), ["[Play]", "b", "[Work]", "a"]);
        assert_eq!(app.index, 0, "the cursor follows the moved group");
        chr(&mut app, 'K');
        assert_eq!(layout(&mut app)[0], "[Play]", "already first");

        chr(&mut app, 'x'); // delete Play: b falls back to Ungrouped
        assert_eq!(layout(&mut app), ["[Work]", "a", "[Ungrouped]", "b"]);
        assert!(!app.config.assign.contains_key("b"));

        let saved = Config::load(&dir.join("config.json")).unwrap();
        assert_eq!(saved.groups, ["Work"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn new_group_needs_no_directory() {
        let (mut app, dir) = app("newgroup", vec![session("a", "done")]);
        chr(&mut app, 'n');
        app.paste("Errands");
        assert_eq!(press(&mut app, KeyCode::Enter), Effect::None);
        assert!(app.input.is_none(), "no second prompt");
        assert_eq!(layout(&mut app), ["[Errands]", "[Ungrouped]", "a"]);
        assert_eq!(app.index, 0, "the cursor lands on the new group");

        chr(&mut app, 'n');
        app.paste("Errands");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.config.groups, ["Errands"], "no duplicates");
        chr(&mut app, 'n');
        app.paste("Ungrouped");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.config.groups, ["Errands"]);

        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down); // a
        move_to(&mut app, "Errands");
        assert_eq!(layout(&mut app), ["[Errands]", "a"]);

        chr(&mut app, 'c'); // starting a session still asks for a directory
        assert!(matches!(
            app.input,
            Some(Input {
                prompt: Prompt::StartDir,
                ..
            })
        ));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn help_opens_with_a_question_mark_and_any_key_closes_it() {
        let (mut app, dir) = app("help", vec![session("a", "done")]);
        chr(&mut app, '?');
        assert!(app.help);
        chr(&mut app, 'q'); // closes the list instead of quitting
        assert!(!app.help);
        assert_eq!(chr(&mut app, 'q'), Effect::Quit);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn names(app: &mut App) -> Vec<String> {
        let rows = app.rows();
        rows.iter()
            .filter_map(|r| r.session.as_ref().map(|s| s.name.clone()))
            .collect()
    }

    fn clear_input(app: &mut App) {
        app.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    }

    #[test]
    fn rename_tag_and_describe_a_session_and_clear_them_again() {
        let (mut app, dir) = app("meta", vec![session("a", "done"), session("b", "done")]);
        press(&mut app, KeyCode::Down); // a

        chr(&mut app, 'r');
        assert_eq!(
            app.input.as_ref().unwrap().text,
            "name-a",
            "starts from the name"
        );
        clear_input(&mut app);
        app.paste("Shiny");
        press(&mut app, KeyCode::Enter);
        assert_eq!(names(&mut app), ["Shiny", "name-b"]);
        assert_eq!(app.config.names["a"], "Shiny");

        chr(&mut app, 't');
        app.paste("Bug, #Urgent  twitch,bug");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.config.tags["a"], ["bug", "urgent", "twitch"]);
        chr(&mut app, 't');
        assert_eq!(app.input.as_ref().unwrap().text, "bug, urgent, twitch");
        press(&mut app, KeyCode::Esc);

        chr(&mut app, 'e');
        app.paste("needs a retry");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.config.notes["a"], "needs a retry");

        // an empty answer clears each of them
        for key in ['r', 't', 'e'] {
            chr(&mut app, key);
            clear_input(&mut app);
            press(&mut app, KeyCode::Enter);
        }
        assert_eq!(names(&mut app), ["name-a", "name-b"]);
        assert!(app.config.tags.is_empty() && app.config.notes.is_empty());

        // all of it needs a session under the cursor
        press(&mut app, KeyCode::Up); // the group header
        chr(&mut app, 'r');
        assert!(app.input.is_none() && !app.message.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn removing_a_session_asks_first_and_forgets_it_afterwards() {
        let (mut app, dir) = app("remove", vec![session("a", "done")]);
        press(&mut app, KeyCode::Down); // a
        chr(&mut app, 'r');
        clear_input(&mut app);
        app.paste("Old one");
        press(&mut app, KeyCode::Enter);
        chr(&mut app, 't');
        app.paste("keep");
        press(&mut app, KeyCode::Enter);
        move_to(&mut app, "Work");

        chr(&mut app, 'd');
        assert!(matches!(
            app.input,
            Some(Input {
                prompt: Prompt::Remove { .. },
                ..
            })
        ));
        assert_eq!(chr(&mut app, 'n'), Effect::None);
        assert!(app.input.is_none(), "anything but y cancels");
        assert_eq!(layout(&mut app), ["[Work]", "a"], "still there");

        chr(&mut app, 'd');
        assert_eq!(
            chr(&mut app, 'y'),
            Effect::Remove {
                id: "a".into(),
                key: "a".into(),
                name: "Old one".into()
            }
        );

        // `claude rm` can refuse, e.g. for a worktree with unpushed work: nothing is lost
        app.receive(Msg::Removed {
            key: "a".into(),
            name: "Old one".into(),
            result: Err("unpushed commits".into()),
        });
        assert!(app.message.contains("could not remove") && app.config.tags.contains_key("a"));

        app.receive(Msg::Removed {
            key: "a".into(),
            name: "Old one".into(),
            result: Ok(()),
        });
        assert!(app.message.contains("Removed Old one"));
        assert!(app.config.names.is_empty() && app.config.tags.is_empty());
        assert!(app.config.assign.is_empty());

        // an interactive session has nothing to remove here
        let mut interactive = session("i", "busy");
        interactive.id = None;
        app.receive(Msg::Files(vec![interactive]));
        press(&mut app, KeyCode::Down);
        chr(&mut app, 'd');
        assert!(app.input.is_none() && app.message.contains("Interactive"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn parses_tags_forgivingly() {
        assert_eq!(parse_tags(""), Vec::<String>::new());
        assert_eq!(parse_tags("  ,, # "), Vec::<String>::new());
        assert_eq!(parse_tags("A b,#c, a"), ["a", "b", "c"]);
        let long = "x".repeat(60);
        assert_eq!(parse_tags(&long)[0].len(), TAG_CHARS);
        let many: String = (0..30).map(|i| format!("t{i} ")).collect();
        assert_eq!(parse_tags(&many).len(), TAGS_MAX);
    }

    #[test]
    fn an_installed_update_asks_for_a_restart_and_u_toggles_it() {
        let (mut app, dir) = app("update", vec![]);
        app.receive(Msg::Updated(Ok("abc1234".into())));
        assert!(app.update_ready && app.ring && app.message.contains("Restart"));
        assert!(app.config.auto_update);
        app.key(KeyEvent::from(KeyCode::Char('U')));
        assert!(!app.config.auto_update);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn toasts_use_the_names_given_here() {
        let (mut app, dir) = app("toastname", vec![session("a", "working")]);
        press(&mut app, KeyCode::Down);
        chr(&mut app, 'r');
        clear_input(&mut app);
        app.paste("Mine");
        press(&mut app, KeyCode::Enter);
        app.receive(Msg::Files(vec![session("a", "done")]));
        assert_eq!(app.toasts[0].name, "Mine");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hovering_a_blinking_row_stops_it_and_other_rows_are_left_alone() {
        let (mut app, dir) = app(
            "hover",
            vec![session("a", "working"), session("b", "working")],
        );
        app.receive(Msg::Files(vec![session("a", "done"), session("b", "done")]));
        assert_eq!(app.attention.len(), 2);
        let rows = app.rows(); // [header, a, b]
        assert!(!app.hover(&rows, 0), "a header has nothing to look at");
        assert!(!app.hover(&rows, 9), "nor has empty space");
        assert!(app.hover(&rows, 1));
        assert!(!app.attention.contains_key("a") && app.attention.contains_key("b"));
        assert!(!app.hover(&rows, 1), "already stopped");
        assert_eq!(app.index, 0, "hovering does not move the cursor");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn right_arrow_opens_a_session_and_unfolds_a_group() {
        let (mut app, dir) = app("right", vec![session("abc", "done")]);
        // on a group header: unfolds, but never folds
        assert_eq!(press(&mut app, KeyCode::Right), Effect::None);
        assert_eq!(
            layout(&mut app),
            ["[Ungrouped]", "abc"],
            "already open stays open"
        );
        press(&mut app, KeyCode::Enter); // folds
        assert_eq!(layout(&mut app), ["[Ungrouped]"]);
        press(&mut app, KeyCode::Right);
        assert_eq!(layout(&mut app), ["[Ungrouped]", "abc"], "unfolded");
        // on a session: opens it, like Enter
        press(&mut app, KeyCode::Down);
        assert_eq!(
            press(&mut app, KeyCode::Right),
            Effect::Attach("abc".into())
        );
        // while typing a prompt it is only a key in the text field
        chr(&mut app, 'n');
        assert_eq!(press(&mut app, KeyCode::Right), Effect::None);
        assert!(app.input.is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn make_group(app: &mut App, name: &str) {
        chr(app, 'n');
        app.paste(name);
        press(app, KeyCode::Enter);
    }

    #[test]
    fn archive_a_group_and_bring_it_back_where_it_was() {
        let (mut app, dir) = app("archive", vec![session("a", "done"), session("b", "done")]);
        press(&mut app, KeyCode::Down); // a
        move_to(&mut app, "Work");
        assert_eq!(layout(&mut app), ["[Work]", "a", "[Ungrouped]", "b"]);

        chr(&mut app, 'a'); // the cursor is on a session of Work: its group goes
        assert_eq!(layout(&mut app), ["[Ungrouped]", "b"]);
        assert_eq!(app.config.archived, ["Work"]);
        assert!(app.message.contains("Archived Work"));

        chr(&mut app, 'A');
        assert!(app.archive);
        assert_eq!(layout(&mut app), ["[Work]", "a"], "only archived groups");
        assert_eq!(
            Config::load(&dir.join("config.json")).unwrap().archived,
            ["Work"],
            "saved"
        );

        chr(&mut app, 'a'); // restores it
        assert!(app.message.contains("Restored Work") && app.config.archived.is_empty());
        assert!(layout(&mut app).is_empty(), "the archive is empty again");
        chr(&mut app, 'A');
        assert_eq!(
            layout(&mut app),
            ["[Work]", "a", "[Ungrouped]", "b"],
            "same place as before"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_archive_has_its_own_rules() {
        let (mut app, dir) = app("archive2", vec![session("a", "done")]);
        // Ungrouped is no group, so it cannot go
        chr(&mut app, 'a');
        assert!(app.message.contains("cannot be archived") && app.config.archived.is_empty());

        // new groups and sessions would land out of sight, so they are refused
        chr(&mut app, 'A');
        for key in ['n', 'c'] {
            chr(&mut app, key);
            assert!(
                app.input.is_none() && app.message.contains("archive"),
                "{key}"
            );
        }
        // Esc leaves, and a second Esc does nothing
        press(&mut app, KeyCode::Esc);
        assert!(!app.archive);
        press(&mut app, KeyCode::Esc);
        assert!(!app.archive);

        // deleting an archived group forgets that it was archived
        make_group(&mut app, "Old");
        chr(&mut app, 'a');
        assert_eq!(app.config.archived, ["Old"]);
        chr(&mut app, 'A');
        chr(&mut app, 'x');
        assert!(app.config.groups.is_empty() && app.config.archived.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reordering_skips_groups_that_are_not_on_screen() {
        let (mut app, dir) = app("archive3", Vec::new());
        for name in ["A", "B", "C"] {
            make_group(&mut app, name);
        }
        assert_eq!(layout(&mut app), ["[A]", "[B]", "[C]"]);
        press(&mut app, KeyCode::Up); // B
        chr(&mut app, 'a'); // archive B
        assert_eq!(layout(&mut app), ["[A]", "[C]"]);

        press(&mut app, KeyCode::Down); // C
        chr(&mut app, 'K');
        assert_eq!(
            layout(&mut app),
            ["[C]", "[A]"],
            "C passed A, not the hidden B"
        );
        chr(&mut app, 'J');
        assert_eq!(layout(&mut app), ["[A]", "[C]"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn archived_sessions_stay_quiet() {
        let (mut app, dir) = app("archive4", vec![session("a", "working")]);
        app.config.groups = vec!["Work".into()];
        app.config.assign.insert("a".into(), "Work".into());
        app.config.archived = vec!["Work".into()];

        assert!(
            !app.animating(),
            "a working session in the archive is out of sight"
        );
        app.receive(Msg::Files(vec![session("a", "done")]));
        assert!(!app.ring && app.toasts.is_empty() && app.attention.is_empty());

        app.receive(Msg::Files(vec![session("a", "working")]));
        app.archive = true;
        assert!(app.animating(), "in the archive it is on screen");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hide_and_show_all() {
        let (mut app, dir) = app("hide", vec![session("a", "done"), session("b", "done")]);
        press(&mut app, KeyCode::Down);
        app.key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::CONTROL));
        assert_eq!(layout(&mut app), ["[Ungrouped]", "b"]);
        press(&mut app, KeyCode::Backspace); // what Ctrl+H sends in most terminals
        assert_eq!(layout(&mut app), Vec::<String>::new());
        chr(&mut app, 'H');
        assert_eq!(layout(&mut app), ["[Ungrouped]", "a", "b"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn move_prompt_completes_group_names() {
        let groups = ["Work".to_string(), "Writing".to_string()];
        assert_eq!(complete_group("W", &groups), "W");
        assert_eq!(complete_group("Wo", &groups), "Work");
        assert_eq!(complete_group("U", &groups), UNGROUPED);
        assert_eq!(complete_group("zz", &groups), "zz");
    }

    #[test]
    fn alerts_when_a_visible_session_stops_working() {
        let (mut app, dir) = app(
            "alerts",
            vec![session("a", "done"), session("b", "working")],
        );
        assert!(!app.ring && app.toasts.is_empty(), "quiet on start-up");
        assert!(app.attention.is_empty() && app.animating(), "b is working");

        app.receive(Msg::Files(vec![
            session("a", "working"),
            session("b", "blocked"),
        ]));
        assert!(app.ring);
        assert_eq!(app.toasts.len(), 1);
        assert_eq!(app.toasts[0].name, "name-b");
        assert_eq!(app.toasts[0].kind, Kind::Input);
        assert_eq!(app.attention["b"].kind, Kind::Input);
        assert!(app.animating());

        // the toast and the blinking row both run out after five seconds
        assert_eq!(ATTENTION_MS, 5000);
        assert_eq!(TOAST_MS, 5000);
        let until = app.toasts[0].until;
        assert_eq!(app.attention["b"].until, until);
        assert!(!app.expire(until - 1) && app.attention.contains_key("b"));
        assert!(app.expire(until));
        assert!(app.toasts.is_empty() && app.attention.is_empty());
        assert!(!app.expire(until), "nothing more to drop");

        app.ring = false;
        chr(&mut app, 'N'); // visual alerts off, sound stays on
        app.receive(Msg::Files(vec![
            session("a", "done"),
            session("b", "blocked"),
        ]));
        assert!(app.ring && app.toasts.is_empty() && !app.attention.contains_key("a"));

        app.ring = false;
        chr(&mut app, 'S');
        app.receive(Msg::Files(vec![
            session("a", "working"),
            session("b", "blocked"),
        ]));
        app.receive(Msg::Files(vec![
            session("a", "done"),
            session("b", "blocked"),
        ]));
        assert!(!app.ring && app.toasts.is_empty(), "both off");

        chr(&mut app, 'N');
        chr(&mut app, 'S');
        press(&mut app, KeyCode::Down); // a
        press(&mut app, KeyCode::Backspace); // hide it
        app.receive(Msg::Files(vec![
            session("a", "working"),
            session("b", "blocked"),
        ]));
        app.receive(Msg::Files(vec![
            session("a", "done"),
            session("b", "blocked"),
        ]));
        assert!(
            !app.ring && app.toasts.is_empty(),
            "hidden sessions stay quiet"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_flashing_row_stops_when_the_cursor_visits_it_or_it_works_again() {
        let (mut app, dir) = app(
            "attention",
            vec![session("a", "working"), session("b", "working")],
        );
        app.receive(Msg::Files(vec![
            session("a", "done"),
            session("b", "failed"),
        ]));
        assert_eq!(app.attention["a"].kind, Kind::Done);
        assert_eq!(app.attention["b"].kind, Kind::Failed);

        press(&mut app, KeyCode::Down); // a
        assert!(!app.attention.contains_key("a"));
        assert!(app.attention.contains_key("b"));

        app.receive(Msg::Files(vec![
            session("a", "done"),
            session("b", "working"),
        ]));
        assert!(app.attention.is_empty(), "busy again, nothing waits");
        assert!(app.animating(), "a working session animates");

        app.receive(Msg::Files(vec![session("a", "done"), session("b", "done")]));
        press(&mut app, KeyCode::Down); // b
        assert_eq!(press(&mut app, KeyCode::Enter), Effect::Attach("b".into()));
        assert!(app.attention.is_empty(), "opening it also counts");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
