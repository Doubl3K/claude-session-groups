//! Dashboard state and what keys do to it. No terminal and no processes here.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::config::{self, Config, complete_dir, norm, short};
use crate::data::{self, Msg, Session};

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
    Task { dir: String },
    Move { key: String },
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
    Start { dir: String, task: String },
}

/// A session stopped working: wanted as a desktop toast and/or a sound.
#[derive(Debug, PartialEq)]
pub struct Alert {
    pub title: String,
    pub body: String,
    pub toast: bool,
    pub sound: bool,
}

pub struct App {
    config_path: PathBuf,
    pub config: Config,
    files: Vec<Session>,
    cli: Vec<Session>,
    removed: HashSet<String>,
    /// State of every session at the last update, to spot working -> done.
    previous: HashMap<String, String>,
    pub alerts: Vec<Alert>,
    pub listed: bool,
    pub error: String,
    pub message: String,
    pub input: Option<Input>,
    /// The key list is open; any key closes it.
    pub help: bool,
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
            alerts: Vec::new(),
            listed: false,
            error: String::new(),
            message: String::new(),
            input: None,
            help: false,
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
        }
    }

    /// Queues an alert for each visible session that just left "working".
    /// A session seen for the first time never alerts, so starting up stays quiet.
    fn track(&mut self) {
        let all = data::merge(&self.files, &self.cli, &self.removed);
        let (toast, sound) = (self.config.notify, self.config.sound);
        if toast || sound {
            for s in &all {
                let was_working = self.previous.get(&s.key).is_some_and(|p| p == "working");
                let stopped = matches!(s.state.as_str(), "done" | "blocked" | "failed");
                if was_working && stopped && !self.config.hidden.contains(&s.key) {
                    self.alerts.push(Alert {
                        title: s.name.clone(),
                        body: format!("Session {}", data::label(&s.state)),
                        toast,
                        sound,
                    });
                }
            }
        }
        self.previous = all.into_iter().map(|s| (s.key, s.state)).collect();
    }

    /// The visible rows; also puts `index` back on the selected one.
    pub fn rows(&mut self) -> Vec<Row> {
        let mut buckets: HashMap<String, Vec<Session>> = HashMap::new();
        for s in data::merge(&self.files, &self.cli, &self.removed) {
            if self.config.hidden.contains(&s.key) {
                continue;
            }
            // an assignment to a deleted group falls back to Ungrouped
            let group = self.config.assign.get(&s.key);
            let group = group.filter(|g| self.config.groups.contains(g));
            buckets
                .entry(group.map_or(UNGROUPED, String::as_str).into())
                .or_default()
                .push(s);
        }
        let ungrouped = buckets
            .contains_key(UNGROUPED)
            .then(|| UNGROUPED.to_string());
        let order: Vec<String> = self
            .config
            .groups
            .iter()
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
            KeyCode::Enter | KeyCode::Char(' ') => match row {
                Some(Row {
                    group,
                    session: None,
                    ..
                }) => {
                    let fold = !self.config.collapsed.contains(group);
                    self.change(|c| config::set(&mut c.collapsed, group, fold));
                }
                Some(Row {
                    session: Some(s), ..
                }) => match &s.id {
                    Some(id) => return Effect::Attach(id.clone()),
                    None => {
                        self.message =
                            "Interactive session: use its own terminal, or /bg it there.".into();
                    }
                },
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
            KeyCode::Char(c @ ('J' | 'K')) => {
                if let Some(Row {
                    group,
                    session: None,
                    ..
                }) = row
                {
                    self.change(|cfg| {
                        let Some(i) = cfg.groups.iter().position(|g| g == group) else {
                            return;
                        };
                        let to = if c == 'K' {
                            i.checked_sub(1)
                        } else {
                            Some(i + 1)
                        };
                        if let Some(to) = to.filter(|&to| to < cfg.groups.len()) {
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
                Prompt::NewGroup | Prompt::Task { .. } => {}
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
        }
        Effect::None
    }

    fn select(&mut self, rows: &[Row], index: usize) {
        if let Some(row) = rows.get(index) {
            self.index = index;
            self.cursor = Some(row.id());
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut Config)) {
        match config::update(&self.config_path, change) {
            Ok(config) => self.config = config,
            Err(e) => self.message = format!("config not saved: {e}"),
        }
    }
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
        assert!(app.alerts.is_empty(), "nothing alerts on start-up");

        app.receive(Msg::Files(vec![
            session("a", "working"),
            session("b", "blocked"),
        ]));
        assert_eq!(
            app.alerts,
            [Alert {
                title: "name-b".into(),
                body: "Session needs input".into(),
                toast: true,
                sound: true
            }]
        );

        app.alerts.clear();
        chr(&mut app, 'N'); // toast off, sound stays on
        app.receive(Msg::Files(vec![
            session("a", "done"),
            session("b", "blocked"),
        ]));
        assert_eq!(app.alerts.len(), 1);
        assert!(!app.alerts[0].toast && app.alerts[0].sound);

        app.alerts.clear();
        chr(&mut app, 'S');
        app.receive(Msg::Files(vec![
            session("a", "working"),
            session("b", "blocked"),
        ]));
        app.receive(Msg::Files(vec![
            session("a", "done"),
            session("b", "blocked"),
        ]));
        assert!(app.alerts.is_empty(), "both off");

        chr(&mut app, 'N');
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
        assert!(app.alerts.is_empty(), "hidden sessions stay quiet");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
