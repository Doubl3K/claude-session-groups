//! Dashboard state and what keys do to it. No terminal and no processes here.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::config::{self, Config, complete_dir, norm, short};
use crate::data::{self, Message, Msg, Session};
use crate::search::Query;

/// Where sessions without a group of their own are listed. Always last.
pub const UNGROUPED: &str = "Ungrouped";
/// The section at the top with the sessions used in the last hour; `w` toggles it.
pub const ACTIVE: &str = "Active";
const ACTIVE_MS: u64 = 60 * 60 * 1000;

/// Ungrouped and Active list sessions but are not groups you can change.
pub fn not_a_group(group: &str) -> bool {
    group == UNGROUPED || group == ACTIVE
}

pub struct Row {
    /// The full path, "parent/child".
    pub group: String,
    /// How many groups it sits in.
    pub depth: usize,
    /// What the header shows: the last part of the path.
    pub label: String,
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

/// A row picked up with the mouse.
pub struct Drag {
    from: (String, Option<String>),
    /// The row it is over, and whether a group would go above it instead of inside.
    pub to: Option<(usize, bool)>,
}

/// What letting go of a dragged row does.
enum Drop {
    Session {
        key: String,
        group: String,
    },
    Group {
        from: String,
        to: String,
        before: Option<String>,
    },
}

pub enum Prompt {
    /// Filters the list while typing.
    Find {
        /// Where the cursor was; Esc goes back there.
        from: Option<(String, Option<String>)>,
    },
    NewGroup,
    StartDir,
    Task {
        dir: String,
        /// Where the new session is filed; `None` leaves it in Ungrouped.
        group: Option<String>,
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
    DescribeGroup {
        group: String,
    },
    /// Waits for `y`; any other key cancels.
    Remove {
        key: String,
        id: String,
        name: String,
    },
    /// Archiving a group; `y` archives, anything else cancels.
    ArchiveGroup {
        group: String,
    },
    /// Deleting a group; `y` deletes, `d` deletes and stops asking, anything else cancels.
    DeleteGroup {
        group: String,
        sessions: usize,
        subgroups: usize,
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
        name: String,
        task: String,
        group: Option<String>,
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
    /// The turn ended with a next step suggested: the row flashes, nothing more.
    Idle,
    /// Waiting for the user ("blocked" in Claude's terms).
    Input,
    Failed,
}

impl Kind {
    fn of(state: &str) -> Option<Kind> {
        match state {
            "done" => Some(Kind::Done),
            "idle" => Some(Kind::Idle),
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

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab {
    General,
    Themes,
}

pub struct App {
    config_path: PathBuf,
    pub config: Config,
    files: Vec<Session>,
    cli: Vec<Session>,
    removed: HashSet<String>,
    /// State of every session at the last update, to spot working -> done.
    previous: HashMap<String, String>,
    /// When each session in Active joined it; newest on top, so rows never jump.
    joined: HashMap<String, u64>,
    pub toasts: Vec<Toast>,
    /// Sessions whose row flashes until the cursor visits them.
    pub attention: HashMap<String, Attention>,
    /// The alert sound is due; whoever owns the audio takes it with `mem::take`.
    pub ring: bool,
    /// A newer version is installed; this one keeps running until restarted.
    pub update_ready: bool,
    /// The last messages of one session, as the preview worker last reported them.
    pub preview: Option<(String, Vec<Message>)>,
    /// Context tokens of the previewed session, by key.
    pub context: Option<(String, u64)>,
    /// Plan usage windows: name, reset time in unix seconds, percent used.
    pub usage: Vec<(&'static str, u64, f64)>,
    pub listed: bool,
    pub error: String,
    pub message: String,
    pub input: Option<Input>,
    /// The key list is open; any key closes it.
    pub help: bool,
    /// The settings popup is open on this tab.
    pub settings: Option<Tab>,
    /// Highlighted line of the open tab.
    pub setting: usize,
    /// The archive is shown instead of the main list.
    pub archive: bool,
    /// Selected row, remembered by identity so it survives reordering.
    cursor: Option<(String, Option<String>)>,
    pub index: usize,
    /// The session opened inside the info pane, and whether the keys go to it.
    pub dock: Option<crate::attach::Dock>,
    pub dock_focus: bool,
    pub drag: Option<Drag>,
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
            joined: HashMap::new(),
            toasts: Vec::new(),
            attention: HashMap::new(),
            ring: false,
            update_ready: false,
            preview: None,
            context: None,
            usage: data::plan_usage(data::now_ms() / 1000),
            listed: false,
            error: String::new(),
            message: String::new(),
            input: None,
            help: false,
            settings: None,
            setting: 0,
            archive: false,
            cursor: None,
            index: 0,
            dock: None,
            dock_focus: false,
            drag: None,
        }
    }

    pub fn receive(&mut self, msg: Msg) {
        match msg {
            Msg::Redraw => {}
            Msg::Files(files) => {
                let now: HashSet<&str> = files.iter().map(|s| s.key.as_str()).collect();
                let gone = self.files.iter().filter(|s| !now.contains(s.key.as_str()));
                self.removed.extend(gone.map(|s| s.key.clone()));
                self.files = files;
                self.track();
            }
            Msg::Cli(Ok(cli)) => {
                self.usage = data::plan_usage(data::now_ms() / 1000);
                self.cli = cli;
                self.listed = true;
                self.error.clear();
                self.track();
            }
            Msg::Cli(Err(e)) => self.error = format!("cannot list sessions: {e}"),
            Msg::Started { group, result } => match result {
                Ok(line) => {
                    // the line is "backgrounded · <id>"; the id is the session's key
                    let id = line.split(' ').nth(2).map(String::from);
                    self.message = line;
                    let group = group.unwrap_or_else(|| UNGROUPED.into());
                    self.change(|c| {
                        if let Some(id) = id.filter(|_| group != UNGROUPED) {
                            c.assign.insert(id, group.clone());
                        }
                        config::set(&mut c.collapsed, &group, false);
                    });
                }
                Err(e) => self.message = format!("start failed: {e}"),
            },
            Msg::Preview {
                key,
                messages,
                context,
            } => {
                self.context = context.map(|c| (key.clone(), c));
                self.preview = Some((key, messages));
            }
            Msg::Updated(Ok(version)) => {
                self.update_ready = true;
                self.message = format!("Update {version} installed. Restart to use it.");
                self.ring |= self.config.sound;
            }
            Msg::Updated(Err(e)) => self.message = format!("update failed: {e}"),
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
        self.config.archived_sessions.iter().any(|k| k == key)
            || archived_in(&self.config.archived, self.group_of(key))
    }

    /// What Tab would put in the prompt for the group name typed so far.
    pub fn suggestion(&self) -> Option<String> {
        let input = self.input.as_ref()?;
        match input.prompt {
            Prompt::NewGroup => suggest(&input.text, &self.config.groups, false),
            Prompt::Move { .. } => suggest(&input.text, &self.config.groups, true),
            _ => None,
        }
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
                if kind != Kind::Idle {
                    self.toasts.push(Toast {
                        kind,
                        name: s.name.clone(),
                        until: now + TOAST_MS,
                    });
                }
            }
            self.ring |= self.config.sound && kind != Kind::Idle;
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

    /// The left button went down on row `index`: select it and pick it up.
    pub fn mouse_down(&mut self, rows: &[Row], index: Option<usize>) {
        self.drag = None;
        if self.input.is_some() || self.help || self.settings.is_some() {
            return;
        }
        if let Some(i) = index.filter(|&i| i < rows.len()) {
            self.select(rows, i);
            self.drag = Some(Drag {
                from: rows[i].id(),
                to: None,
            });
        }
    }

    /// The dragged row is over row `index`; `left` when the pointer is at the left
    /// edge, where a group goes above a header instead of inside it. True when the
    /// target changed, so it is redrawn.
    pub fn mouse_drag(&mut self, rows: &[Row], index: Option<usize>, left: bool) -> bool {
        let Some(drag) = &self.drag else {
            return false;
        };
        let to = index.and_then(|i| {
            let row = rows.get(i)?;
            Some((i, left && drag.from.1.is_none() && row.session.is_none()))
        });
        if to == drag.to {
            return false;
        }
        let plan = to.map(|(i, above)| self.plan(&drag.from, &rows[i], above));
        self.message = match plan {
            Some(Ok(drop)) => format!("Drop: {}", describe(&drop)),
            Some(Err(why)) => why,
            None => String::new(),
        };
        if let Some(drag) = &mut self.drag {
            drag.to = to;
        }
        true
    }

    /// The button came up: move what was dragged to where it is.
    pub fn mouse_up(&mut self, rows: &[Row]) {
        let Some(Drag {
            from,
            to: Some((i, above)),
        }) = self.drag.take()
        else {
            return;
        };
        let Some(target) = rows.get(i) else {
            return;
        };
        match self.plan(&from, target, above) {
            Ok(drop) => {
                self.message = format!("Moved: {}", describe(&drop));
                self.apply(drop);
            }
            Err(why) => self.message = why,
        }
    }

    /// What dropping `from` on `target` would do; an empty error means nothing.
    fn plan(
        &self,
        from: &(String, Option<String>),
        target: &Row,
        above: bool,
    ) -> Result<Drop, String> {
        let (group, key) = from;
        let t = &target.group;
        if t == ACTIVE {
            return Err("Active fills itself with the sessions of the last hour.".into());
        }
        if let Some(key) = key {
            if t == group {
                return Err(String::new());
            }
            return Ok(Drop::Session {
                key: key.clone(),
                group: t.clone(),
            });
        }
        if not_a_group(group) {
            return Err(format!("{group} is not a group, so it cannot be moved."));
        }
        let parent = |g: &str| g.rsplit_once('/').map(|(p, _)| p.to_string());
        let (new_parent, before) = if above && t != UNGROUPED {
            (parent(t), Some(t.clone()))
        } else if t == UNGROUPED {
            (None, None)
        } else {
            (Some(t.clone()), None)
        };
        if before.as_ref() == Some(group) {
            return Err(String::new());
        }
        if new_parent.as_deref().is_some_and(|p| under(p, group)) {
            return Err(format!("{group} cannot go inside itself."));
        }
        let name = group.rsplit('/').next().unwrap_or(group);
        let to = new_parent.map_or_else(|| name.to_string(), |p| format!("{p}/{name}"));
        if to != *group && self.config.groups.contains(&to) {
            return Err(format!("{to} already exists."));
        }
        if to == *group && before.is_none() {
            return Err(String::new());
        }
        Ok(Drop::Group {
            from: group.clone(),
            to,
            before,
        })
    }

    fn apply(&mut self, drop: Drop) {
        match drop {
            Drop::Session { key, group } => self.assign(key, group),
            Drop::Group { from, to, before } => {
                self.change(|c| move_group(c, &from, &to, before.as_deref()));
                self.cursor = Some((to, None));
            }
        }
    }

    /// Puts the session in `group`, made if missing; Ungrouped takes it out of all.
    fn assign(&mut self, key: String, group: String) {
        self.change(|c| {
            if group == UNGROUPED {
                c.assign.remove(&key);
            } else {
                add_group(c, &group);
                c.assign.insert(key.clone(), group.clone());
            }
        });
        self.cursor = Some((group, Some(key)));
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

    /// What Ctrl+F looks for; `None` while nothing is typed, which shows everything.
    pub fn query(&self) -> Option<Query> {
        match &self.input {
            Some(Input {
                prompt: Prompt::Find { .. },
                text,
            }) => Query::new(text),
            _ => None,
        }
    }

    /// The matches as a flat list, closest first, then latest used. Folded groups count.
    fn matches(&self, query: &Query) -> Vec<Row> {
        let c = &self.config;
        let mut found: Vec<(usize, Row)> = Vec::new();
        for s in self.sessions() {
            if c.hidden.contains(&s.key) || self.archived(&s.key) != self.archive {
                continue;
            }
            let group = self.group_of(&s.key);
            let tags = c.tags.get(&s.key).map(|t| t.join(" "));
            let note = c.notes.get(&s.key).map_or("", String::as_str);
            let rest = format!("{}\n{group}\n{note}", tags.unwrap_or_default());
            if let Some(score) = query.score(&s.name, &rest) {
                let row = Row {
                    group: group.into(),
                    depth: 0,
                    label: String::new(),
                    session: Some(s),
                    states: Vec::new(),
                };
                found.push((score, row));
            }
        }
        found.sort_by_key(|(score, row)| {
            let active = row.session.as_ref().map_or(0, |s| s.active);
            (*score, std::cmp::Reverse(active))
        });
        found.into_iter().map(|(_, row)| row).collect()
    }

    /// The visible rows; also puts `index` back on the selected one.
    pub fn rows(&mut self) -> Vec<Row> {
        let rows = match self.query() {
            Some(query) => self.matches(&query),
            None => self.tree_rows(),
        };
        self.index = rows
            .iter()
            .position(|r| Some(r.id()) == self.cursor)
            .unwrap_or_else(|| self.index.min(rows.len().saturating_sub(1)));
        self.cursor = rows.get(self.index).map(Row::id);
        rows
    }

    fn tree_rows(&mut self) -> Vec<Row> {
        let mut buckets: HashMap<String, Vec<Session>> = HashMap::new();
        let now = data::now_ms();
        let mut active = Vec::new();
        for s in self.sessions() {
            if self.config.hidden.contains(&s.key) || self.archived(&s.key) != self.archive {
                continue;
            }
            let recent = s.state == "working" || now.saturating_sub(s.active) < ACTIVE_MS;
            if self.config.active && !self.archive && recent {
                active.push(s.clone());
            }
            buckets
                .entry(self.group_of(&s.key).into())
                .or_default()
                .push(s);
        }
        // the archive shows the archived groups and the groups of archived sessions
        let ungrouped = buckets
            .contains_key(UNGROUPED)
            .then(|| (UNGROUPED.to_string(), 0, UNGROUPED.to_string()));
        let shown: Vec<String> = self
            .config
            .groups
            .iter()
            .filter(|g| {
                archived_in(&self.config.archived, g) == self.archive
                    || (self.archive && buckets.contains_key(*g))
            })
            .cloned()
            .collect();
        let order: Vec<_> = tree(&shown).into_iter().chain(ungrouped).collect();

        let mut rows = Vec::new();
        self.joined
            .retain(|k, _| active.iter().any(|s| s.key == *k));
        if !active.is_empty() {
            for s in &active {
                self.joined.entry(s.key.clone()).or_insert(now);
            }
            // ties (everything at start-up) fall back to the latest activity
            active.sort_by_key(|s| std::cmp::Reverse((self.joined[&s.key], s.active)));
            let mut counts = BTreeMap::new();
            for s in &active {
                *counts.entry(s.state.clone()).or_insert(0) += 1;
            }
            rows.push(Row {
                group: ACTIVE.into(),
                depth: 0,
                label: ACTIVE.into(),
                session: None,
                states: counts.into_iter().collect(),
            });
            if !self.config.collapsed.iter().any(|c| c == ACTIVE) {
                rows.extend(active.into_iter().map(|s| Row {
                    group: ACTIVE.into(),
                    depth: 0,
                    label: String::new(),
                    session: Some(s),
                    states: Vec::new(),
                }));
            }
        }
        for (group, depth, label) in order {
            // a group inside a folded one is out of sight
            if self
                .config
                .collapsed
                .iter()
                .any(|c| *c != group && under(&group, c))
            {
                continue;
            }
            // a header counts everything inside it, so a folded group is not "empty"
            let mut counts = BTreeMap::new();
            for s in buckets
                .iter()
                .filter(|(g, _)| under(g, &group))
                .flat_map(|(_, v)| v)
            {
                *counts.entry(s.state.clone()).or_insert(0) += 1;
            }
            let mut members = buckets.remove(&group).unwrap_or_default();
            members.sort_by(|a, b| (&b.created, b.started).cmp(&(&a.created, a.started)));
            rows.push(Row {
                group: group.clone(),
                depth,
                label,
                session: None,
                states: counts.into_iter().collect(),
            });
            if !self.config.collapsed.contains(&group) {
                rows.extend(members.into_iter().map(|s| Row {
                    group: group.clone(),
                    depth,
                    label: String::new(),
                    session: Some(s),
                    states: Vec::new(),
                }));
            }
        }
        rows
    }

    pub fn key(&mut self, key: KeyEvent) -> Effect {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            return Effect::Quit;
        }
        if self.input.is_some() {
            // Shift+Enter needs the keyboard protocol; Alt+Enter and Ctrl+J work everywhere
            let newline = (key.code == KeyCode::Enter
                && key
                    .modifiers
                    .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT))
                || (ctrl && key.code == KeyCode::Char('j'));
            return self.input_key(key.code, ctrl, newline);
        }
        if std::mem::take(&mut self.help) {
            return Effect::None;
        }
        if let Some(tab) = self.settings {
            self.settings_key(tab, key.code);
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
            KeyCode::Char('f') if ctrl => {
                self.input = Some(Input {
                    prompt: Prompt::Find {
                        from: self.cursor.clone(),
                    },
                    text: String::new(),
                });
            }
            KeyCode::Char('H') => {
                self.message = format!("{} hidden sessions shown again.", self.config.hidden.len());
                self.change(|c| c.hidden.clear());
            }
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('.') => self.open_settings(Tab::General),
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
                }) => return self.open(s),
                None => {}
            },
            // a new group or session would appear in the main list, out of sight from here
            KeyCode::Char('n' | 'c' | 'i') if self.archive => {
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
                Some(Row {
                    group,
                    session: None,
                    ..
                }) if not_a_group(group) => {
                    self.message = format!("{group} is not a group, so it cannot be archived.");
                }
                // archiving hides the whole group, so it asks first
                Some(Row { group, .. }) if !self.archive => {
                    self.input = Some(Input {
                        prompt: Prompt::ArchiveGroup {
                            group: group.clone(),
                        },
                        text: String::new(),
                    });
                }
                Some(Row { group, .. }) => {
                    self.message = format!("Restored {group} to the main list.");
                    // a group in an archived one comes back with all of it
                    self.change(|c| c.archived.retain(|a| !under(group, a)));
                }
                None => {}
            },
            KeyCode::Char('n') => {
                self.input = Some(Input {
                    prompt: Prompt::NewGroup,
                    text: String::new(),
                });
            }
            // straight to the task: the session starts where the cursor is, in its group
            KeyCode::Char('i') => {
                let dir = row
                    .and_then(|r| r.session.as_ref())
                    .map_or_else(|| norm("."), |s| s.cwd.clone());
                let group = row.map(|r| match &r.session {
                    Some(s) if r.group == ACTIVE => self.group_of(&s.key).to_string(),
                    _ => r.group.clone(),
                });
                let group = group.filter(|g| !not_a_group(g));
                self.input = Some(Input {
                    prompt: Prompt::Task { dir, group },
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
            KeyCode::Char('e') if matches!(row, Some(Row { session: None, group, .. }) if group == ACTIVE) =>
            {
                self.message = "Active is the sessions used in the last hour; w hides it.".into();
            }
            KeyCode::Char('e') if matches!(row, Some(Row { session: None, .. })) => {
                let group = row.map(|r| r.group.clone()).unwrap_or_default();
                let text = self.config.group_notes.get(&group).cloned();
                self.input = Some(Input {
                    prompt: Prompt::DescribeGroup { group },
                    text: text.unwrap_or_default(),
                });
            }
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
                        // the neighbours that are on screen and in the same parent: other
                        // groups sit in between, and must not eat a key press
                        let parent = |g: &str| g.rsplit_once('/').map(|(p, _)| p.to_string());
                        let shown: Vec<usize> = (0..cfg.groups.len())
                            .filter(|&j| {
                                let g = &cfg.groups[j];
                                parent(g) == parent(&cfg.groups[i])
                                    && archived_in(&cfg.archived, g) == archive
                            })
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
                    session: Some(s), ..
                }) => {
                    // archived, not removed: the session and its conversation stay
                    let to_archive = !self.archive;
                    self.message = if to_archive {
                        format!("Archived {}. Shift+A shows the archive.", s.name)
                    } else {
                        format!("Restored {} (a restores its group).", s.name)
                    };
                    self.attention.remove(&s.key);
                    self.change(|c| config::set(&mut c.archived_sessions, &s.key, to_archive));
                }
                Some(Row {
                    group,
                    session: None,
                    ..
                }) if !not_a_group(group) => {
                    let sessions = self
                        .sessions()
                        .iter()
                        .filter(|s| under(self.group_of(&s.key), group))
                        .count();
                    let subgroups = self
                        .config
                        .groups
                        .iter()
                        .filter(|g| *g != group && under(g, group))
                        .count();
                    if !self.config.confirm_delete {
                        self.delete_group(group);
                    } else {
                        let group = group.clone();
                        self.input = Some(Input {
                            prompt: Prompt::DeleteGroup {
                                group,
                                sessions,
                                subgroups,
                            },
                            text: String::new(),
                        });
                    }
                }
                _ => self.message = "x archives a session or deletes a group.".into(),
            },
            KeyCode::Char('N') => {
                self.message = format!("Notifications {}.", on_off(!self.config.notify));
                self.change(|c| c.notify = !c.notify);
            }
            KeyCode::Char('p') => {
                self.message = format!("Docked sessions {}.", on_off(!self.config.dock));
                self.change(|c| c.dock = !c.dock);
            }
            KeyCode::Char('S') => {
                self.message = format!("Sound {}.", on_off(!self.config.sound));
                self.change(|c| c.sound = !c.sound);
            }
            // z folds every group but Active; once all are folded it opens them all.
            // Z folds the same way, and the next Z brings back the folds from before.
            KeyCode::Char(c @ ('z' | 'Z')) => {
                let mut all: Vec<String> = self.config.groups.clone();
                all.push(UNGROUPED.into());
                let fold = if c == 'Z' {
                    self.config.folded_from.is_none()
                } else {
                    all.iter().any(|g| !self.config.collapsed.contains(g))
                };
                if fold && let Some(r) = row.filter(|r| r.group != ACTIVE) {
                    // the cursor's session is about to vanish: stay on its group's top group
                    let top = r.group.split('/').next().unwrap_or(&r.group).to_string();
                    self.cursor = Some((top, None));
                }
                self.change(|cfg| {
                    let before = std::mem::take(&mut cfg.collapsed);
                    let active = before.iter().any(|g| g == ACTIVE);
                    cfg.collapsed = match (c, fold) {
                        ('Z', false) => cfg.folded_from.take().unwrap_or_default(),
                        (_, true) => all,
                        _ => Vec::new(),
                    };
                    if c == 'Z' && fold {
                        cfg.folded_from = Some(before);
                    }
                    // Active keeps whatever fold it has now
                    cfg.collapsed.retain(|g| g != ACTIVE);
                    if active {
                        cfg.collapsed.push(ACTIVE.into());
                    }
                });
            }
            KeyCode::Char('w') => {
                self.message = format!("Active section {}.", on_off(!self.config.active));
                self.change(|c| c.active = !c.active);
            }
            KeyCode::Char('U') => {
                self.message = format!("Auto-update {}.", on_off(!self.config.auto_update));
                self.change(|c| c.auto_update = !c.auto_update);
            }
            _ => {}
        }
        Effect::None
    }

    fn open_settings(&mut self, tab: Tab) {
        self.settings = Some(tab);
        self.setting = match tab {
            Tab::General => 0,
            Tab::Themes => crate::ui::THEMES
                .iter()
                .position(|t| t.0 == self.config.theme)
                .unwrap_or(0),
        };
    }

    fn settings_key(&mut self, tab: Tab, code: KeyCode) {
        let len = match tab {
            Tab::General => 5,
            Tab::Themes => crate::ui::THEMES.len(),
        };
        match code {
            KeyCode::Esc | KeyCode::Char('q' | '.') => self.settings = None,
            KeyCode::Char('g') => self.open_settings(Tab::General),
            KeyCode::Char('t') => self.open_settings(Tab::Themes),
            KeyCode::Tab | KeyCode::BackTab => self.open_settings(match tab {
                Tab::General => Tab::Themes,
                Tab::Themes => Tab::General,
            }),
            KeyCode::Down | KeyCode::Char('j') => self.setting = (self.setting + 1).min(len - 1),
            KeyCode::Up | KeyCode::Char('k') => self.setting = self.setting.saturating_sub(1),
            KeyCode::Enter | KeyCode::Char(' ') => match (tab, self.setting) {
                (Tab::General, 0) => self.change(|c| c.notify = !c.notify),
                (Tab::General, 1) => self.change(|c| c.sound = !c.sound),
                (Tab::General, 2) => self.change(|c| c.dock = !c.dock),
                (Tab::General, 3) => self.change(|c| c.confirm_delete = !c.confirm_delete),
                (Tab::General, _) => self.change(|c| c.auto_update = !c.auto_update),
                (Tab::Themes, i) => self.change(|c| c.theme = crate::ui::THEMES[i].0.into()),
            },
            _ => {}
        }
    }

    /// Pasted text only ever goes into a prompt, so it cannot trigger commands.
    pub fn paste(&mut self, text: &str) {
        if let Some(input) = &mut self.input {
            let text = text.trim_end().replace("\r\n", "\n");
            // the task keeps its line breaks; one-line prompts get spaces
            let keep = if matches!(input.prompt, Prompt::Task { .. }) {
                '\n'
            } else {
                ' '
            };
            let text = text
                .replace(['\r', '\n'], &keep.to_string())
                .replace('\t', " ");
            input
                .text
                .extend(text.chars().filter(|c| *c == '\n' || !c.is_control()));
        }
        self.search_changed();
    }

    /// The groups inside go too; their sessions fall back to Ungrouped.
    fn delete_group(&mut self, group: &str) {
        self.change(|c| {
            c.groups.retain(|g| !under(g, group));
            c.assign.retain(|_, g| !under(g, group));
            c.group_notes.retain(|g, _| !under(g, group));
            c.collapsed.retain(|g| !under(g, group));
            c.archived.retain(|g| !under(g, group));
        });
    }

    fn open(&mut self, s: &Session) -> Effect {
        match &s.id {
            Some(id) => {
                self.attention.remove(&s.key);
                Effect::Attach(id.clone())
            }
            None => {
                self.message = "Interactive session: use its own terminal, or /bg it there.".into();
                Effect::None
            }
        }
    }

    /// After an edit of the search text: the best match is selected, and with nothing
    /// left to search for the cursor is back where it was.
    fn search_changed(&mut self) {
        let searching = self.query().is_some();
        if let Some(Input {
            prompt: Prompt::Find { from },
            ..
        }) = &self.input
        {
            self.cursor = from.clone().filter(|_| !searching);
            self.index = 0;
        }
    }

    /// The keys a search has beyond typing; `None` leaves the key to the text field.
    fn find_key(&mut self, code: KeyCode, ctrl: bool) -> Option<Effect> {
        let Some(Input {
            prompt: Prompt::Find { from },
            ..
        }) = &self.input
        else {
            return None;
        };
        let from = from.clone();
        match code {
            KeyCode::Esc => {
                self.input = None;
                self.cursor = from;
            }
            KeyCode::Down | KeyCode::Up | KeyCode::Char('n' | 'p')
                if ctrl || !matches!(code, KeyCode::Char(_)) =>
            {
                let rows = self.rows();
                let to = match code {
                    KeyCode::Down | KeyCode::Char('n') => self.index + 1,
                    _ => self.index.saturating_sub(1),
                };
                self.select(&rows, to);
            }
            KeyCode::Enter => {
                let rows = self.rows();
                let searching = self.query().is_some();
                let row = rows.get(self.index);
                let Some((row, s)) = row.and_then(|r| Some((r, r.session.as_ref()?))) else {
                    return Some(Effect::None); // no match: keep typing
                };
                self.input = None;
                if searching {
                    self.reveal(&row.group, &s.key);
                }
                return Some(self.open(s));
            }
            _ => return None,
        }
        Some(Effect::None)
    }

    /// Puts the cursor on a session in the full list: in Active when it is there, else
    /// in its group, which is unfolded like nvim opens folds on a search hit.
    fn reveal(&mut self, group: &str, key: &str) {
        self.cursor = Some((ACTIVE.into(), Some(key.into())));
        if self.tree_rows().iter().any(|r| Some(r.id()) == self.cursor) {
            return;
        }
        self.cursor = Some((group.into(), Some(key.into())));
        if self.config.collapsed.iter().any(|g| under(group, g)) {
            self.change(|c| c.collapsed.retain(|g| !under(group, g)));
        }
    }

    // shortcut: edits at the end of the line only; add a cursor if long tasks hurt
    fn input_key(&mut self, code: KeyCode, ctrl: bool, newline: bool) -> Effect {
        if let Some(Input {
            prompt: Prompt::Remove { .. } | Prompt::DeleteGroup { .. } | Prompt::ArchiveGroup { .. },
            ..
        }) = &self.input
        {
            // a question, not a text field: y confirms, anything else cancels
            if code == KeyCode::Char('y') && !ctrl {
                return self.submit();
            }
            // d: delete, and stop asking
            if code == KeyCode::Char('d')
                && !ctrl
                && matches!(
                    self.input,
                    Some(Input {
                        prompt: Prompt::DeleteGroup { .. },
                        ..
                    })
                )
            {
                self.change(|c| c.confirm_delete = false);
                self.message =
                    "Groups are deleted without asking. Turn it back on in settings.".into();
                return self.submit();
            }
            self.input = None;
            return Effect::None;
        }
        if let Some(effect) = self.find_key(code, ctrl) {
            return effect;
        }
        let Some(input) = &mut self.input else {
            return Effect::None;
        };
        let multiline = matches!(input.prompt, Prompt::Task { .. });
        match code {
            _ if newline && multiline => input.text.push('\n'),
            KeyCode::Esc => self.input = None,
            KeyCode::Enter => return self.submit(),
            KeyCode::Backspace => {
                input.text.pop();
            }
            KeyCode::Char('u') if ctrl => input.text.clear(),
            KeyCode::Tab => match input.prompt {
                Prompt::StartDir => input.text = complete_dir(&input.text),
                Prompt::NewGroup | Prompt::Move { .. } => {
                    let with_ungrouped = matches!(input.prompt, Prompt::Move { .. });
                    if let Some(s) = suggest(&input.text, &self.config.groups, with_ungrouped) {
                        input.text = s;
                    }
                }
                _ => {}
            },
            KeyCode::Char(c) if !ctrl => input.text.push(c),
            _ => return Effect::None,
        }
        self.search_changed();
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
            Prompt::DeleteGroup { group, .. } => {
                self.delete_group(&group);
                return Effect::None;
            }
            Prompt::ArchiveGroup { group } => {
                self.message = format!("Archived {group}. Shift+A shows the archive.");
                self.change(|c| config::set(&mut c.archived, &group, true));
                return Effect::None;
            }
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
            Prompt::DescribeGroup { group } => {
                self.change(|c| match text {
                    "" => drop(c.group_notes.remove(&group)),
                    _ => drop(c.group_notes.insert(group.clone(), cap(text, NOTE_CHARS))),
                });
                return Effect::None;
            }
            other => other,
        };
        if text.is_empty() {
            return Effect::None;
        }
        match prompt {
            Prompt::Task { dir, group } => {
                self.message = "Starting…".into();
                // the first line names the session, the whole text is the task
                let name = cap(text.lines().next().unwrap_or("").trim(), NAME_CHARS);
                return Effect::Start {
                    dir,
                    name,
                    task: text.into(),
                    group,
                };
            }
            Prompt::NewGroup => {
                let group = clean_group(text);
                if group.is_empty() {
                    return Effect::None;
                }
                if self.config.groups.contains(&group) && archived_in(&self.config.archived, &group)
                {
                    self.message =
                        format!("{group} already exists in the archive: Shift+A shows it.");
                } else if group == UNGROUPED || self.config.groups.contains(&group) {
                    self.message = format!("{group} already exists.");
                } else {
                    self.change(|c| add_group(c, &group));
                    self.cursor = Some((group, None));
                }
            }
            Prompt::Move { key } => {
                let group = clean_group(text);
                if group.is_empty() {
                    return Effect::None;
                }
                self.assign(key, group);
            }
            Prompt::StartDir => {
                let dir = norm(text);
                if Path::new(&dir).is_dir() {
                    self.input = Some(Input {
                        prompt: Prompt::Task { dir, group: None },
                        text: String::new(),
                    });
                } else {
                    self.message = format!("not a directory: {dir}");
                }
            }
            // handled above, Find in `find_key`
            Prompt::Find { .. }
            | Prompt::Remove { .. }
            | Prompt::DeleteGroup { .. }
            | Prompt::ArchiveGroup { .. }
            | Prompt::Rename { .. }
            | Prompt::Tags { .. }
            | Prompt::Describe { .. }
            | Prompt::DescribeGroup { .. } => {}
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

pub fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// `group` is `root` or inside it.
fn under(group: &str, root: &str) -> bool {
    group == root
        || group
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// The group, or a group around it, is archived.
fn archived_in(archived: &[String], group: &str) -> bool {
    archived.iter().any(|a| under(group, a))
}

/// "a / b//c" becomes "a/b/c".
fn clean_group(text: &str) -> String {
    let parts: Vec<&str> = text
        .split('/')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    parts.join("/")
}

/// Adds the group and every group around it that is missing.
fn add_group(config: &mut Config, group: &str) {
    let mut path = String::new();
    for part in group.split('/') {
        if !path.is_empty() {
            path.push('/');
        }
        path.push_str(part);
        if !config.groups.contains(&path) {
            config.groups.push(path.clone());
        }
        config.collapsed.retain(|c| *c != path); // so the new group is in sight
    }
}

/// Moves group `from` and everything in it to the path `to`, placed just before group
/// `before` or else last. Sessions, notes, folds and the archive follow it.
fn move_group(c: &mut Config, from: &str, to: &str, before: Option<&str>) {
    let rename = |g: &str| under(g, from).then(|| format!("{to}{}", &g[from.len()..]));
    let (moved, mut rest): (Vec<String>, Vec<String>) =
        c.groups.drain(..).partition(|g| under(g, from));
    let at = before
        .and_then(|b| rest.iter().position(|g| g == b))
        .unwrap_or(rest.len());
    rest.splice(at..at, moved.iter().filter_map(|g| rename(g)));
    c.groups = rest;
    for g in c
        .assign
        .values_mut()
        .chain(&mut c.collapsed)
        .chain(&mut c.archived)
    {
        if let Some(new) = rename(g) {
            *g = new;
        }
    }
    c.group_notes = std::mem::take(&mut c.group_notes)
        .into_iter()
        .map(|(g, note)| (rename(&g).unwrap_or(g), note))
        .collect();
}

/// The status line text for a drop.
fn describe(drop: &Drop) -> String {
    match drop {
        Drop::Session { group, .. } if group == UNGROUPED => "session to Ungrouped".into(),
        Drop::Session { group, .. } => format!("session into {group}"),
        Drop::Group {
            to,
            before: Some(b),
            ..
        } => format!("{to} above {b}"),
        Drop::Group { from, to, .. } => format!("{from} → {to}"),
    }
}

/// The groups as a tree in display order: each one with its depth and the name shown.
/// A group whose parent is missing is listed at the top under its full path.
fn tree(groups: &[String]) -> Vec<(String, usize, String)> {
    fn parent(g: &str) -> Option<&str> {
        g.rsplit_once('/').map(|(p, _)| p)
    }
    fn walk(
        g: &str,
        depth: usize,
        label: &str,
        groups: &[String],
        out: &mut Vec<(String, usize, String)>,
    ) {
        out.push((g.into(), depth, label.into()));
        for child in groups.iter().filter(|c| parent(c) == Some(g)) {
            let name = child.rsplit('/').next().unwrap_or(child);
            walk(child, depth + 1, name, groups, out);
        }
    }
    let mut out = Vec::new();
    for g in groups
        .iter()
        .filter(|g| parent(g).is_none_or(|p| !groups.iter().any(|x| x == p)))
    {
        walk(g, 0, g, groups, &mut out);
    }
    out
}

/// Edit distance between two strings.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (diagonal + usize::from(ca != *cb))
                .min(above + 1)
                .min(row[j] + 1);
            diagonal = above;
        }
    }
    row[b.len()]
}

/// The whole text with its last part (after the last `/`) completed to the best
/// group of that level: a name that starts with it, else the closest by edit
/// distance. `None` when nothing is close or it is already complete.
fn suggest(text: &str, groups: &[String], with_ungrouped: bool) -> Option<String> {
    let (parent, part) = text.rsplit_once('/').unwrap_or(("", text));
    if part.is_empty() {
        return None;
    }
    let level = groups.iter().filter_map(|g| match g.rsplit_once('/') {
        Some((p, name)) if p == parent => Some(name),
        None if parent.is_empty() && !text.contains('/') => Some(g.as_str()),
        _ => None,
    });
    let ungrouped = (with_ungrouped && !text.contains('/')).then_some(UNGROUPED);
    let typed = part.to_lowercase();
    let len = typed.chars().count();
    let (_, name) = level
        .chain(ungrouped)
        .filter(|name| *name != part)
        .filter_map(|name| {
            let lower = name.to_lowercase();
            if lower.starts_with(&typed) {
                return Some((0, name));
            }
            // a typo is judged on the same number of letters, so "exstin" fits "existingGroup"
            let start: String = lower.chars().take(len).collect();
            let d = distance(&typed, &lower).min(distance(&typed, &start));
            (len >= 3 && d <= len / 3).then_some((d, name))
        })
        .min_by_key(|(d, _)| *d)?;
    Some(format!("{}{name}", &text[..text.len() - part.len()]))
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

    #[test]
    fn ctrl_f_shows_only_matches_and_esc_goes_back() {
        let named = |key: &str, name: &str| Session {
            name: name.into(),
            ..session(key, "done")
        };
        let sessions = vec![
            named("a", "Stream overlay"),
            named("b", "Overlap check"),
            named("c", "Desk cables"),
        ];
        let (mut app, dir) = app("find", sessions);
        app.change(|c| {
            c.groups = vec!["G".into(), "G/Sub".into()];
            c.assign.insert("a".into(), "G/Sub".into());
            c.collapsed = vec!["G".into(), "G/Sub".into()];
        });
        let shown = |app: &mut App| -> Vec<String> {
            let rows = app.rows();
            rows.iter()
                .map(|r| r.session.as_ref().map_or("-", |s| &s.key).into())
                .collect()
        };
        let last = app.rows().len() - 1;
        let rows = app.rows();
        app.select(&rows, last);
        let (before, cursor) = (shown(&mut app), app.cursor.clone());
        let find = |app: &mut App, text: &str| {
            app.key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
            text.chars().for_each(|c| drop(chr(app, c)));
        };

        find(&mut app, "");
        assert_eq!(shown(&mut app), before); // nothing typed: nothing filtered
        chr(&mut app, 'q'); // a letter, not a command
        assert!(shown(&mut app).is_empty());
        assert!(matches!(press(&mut app, KeyCode::Enter), Effect::None));
        assert!(app.input.is_some()); // no match: Enter keeps the search open
        press(&mut app, KeyCode::Backspace);
        assert_eq!((shown(&mut app), &app.cursor), (before.clone(), &cursor));
        press(&mut app, KeyCode::Esc);

        // both are close, the exact one is first, also out of a folded group
        find(&mut app, "overlay");
        assert_eq!(shown(&mut app), ["a", "b"]);
        press(&mut app, KeyCode::Down);
        assert_eq!(app.index, 1);
        press(&mut app, KeyCode::Esc);
        assert_eq!((shown(&mut app), &app.cursor), (before, &cursor));

        // a typo still finds it; Enter opens it and unfolds the way to it
        find(&mut app, "overlqy stream");
        assert_eq!(shown(&mut app), ["a"]);
        let effect = press(&mut app, KeyCode::Enter);
        assert!(matches!(effect, Effect::Attach(id) if id == "a"));
        assert!(app.input.is_none() && app.config.collapsed.is_empty());
        let rows = app.rows();
        assert_eq!(rows[app.index].session.as_ref().unwrap().key, "a");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn active_lists_the_last_hour_on_top_and_toggles() {
        let mut recent = session("r", "done");
        recent.active = data::now_ms() - 10 * 60 * 1000;
        let (mut app, dir) = app(
            "active",
            vec![session("old", "done"), recent, session("w", "working")],
        );
        let rows = app.rows();
        assert_eq!(rows[0].label, ACTIVE);
        let keys: Vec<_> = rows
            .iter()
            .take_while(|r| r.group == ACTIVE)
            .filter_map(|r| r.session.as_ref())
            .map(|s| s.key.as_str())
            .collect();
        assert_eq!(keys.len(), 2);
        assert!(keys.contains(&"r") && keys.contains(&"w") && !keys.contains(&"old"));
        // nothing can be dropped onto it, and it is no group to archive
        drag(&mut app, rows.len() - 1, 0, false);
        assert!(app.config.assign.is_empty());
        // z folds everything but Active, and again opens it all
        app.change(|c| c.groups = vec!["G".into()]);
        chr(&mut app, 'z');
        let rows = app.rows();
        assert!(
            rows.iter()
                .filter(|r| r.session.is_some())
                .all(|r| r.group == ACTIVE)
        );
        chr(&mut app, 'z');
        assert!(app.config.collapsed.is_empty());
        // Z folds the same, and the next Z brings back the folds from before
        app.change(|c| c.collapsed = vec!["G".into()]);
        chr(&mut app, 'Z');
        assert!(app.config.collapsed.contains(&UNGROUPED.to_string()));
        chr(&mut app, 'Z');
        assert_eq!(app.config.collapsed, vec!["G".to_string()]);
        assert!(app.config.folded_from.is_none());
        chr(&mut app, 'w');
        assert!(app.rows().iter().all(|r| r.group != ACTIVE));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Drags row `from` onto row `to` and lets go.
    fn drag(app: &mut App, from: usize, to: usize, left: bool) {
        let rows = app.rows();
        app.mouse_down(&rows, Some(from));
        app.mouse_drag(&rows, Some(to), left);
        app.mouse_up(&rows);
    }

    #[test]
    fn drags_sessions_and_groups() {
        let (mut app, dir) = app("drag", vec![session("s1", "done"), session("s2", "done")]);
        app.change(|c| {
            c.groups = vec!["A".into(), "B".into(), "B/C".into()];
            c.assign.insert("s1".into(), "B/C".into());
            c.group_notes.insert("B/C".into(), "note".into());
        });
        assert_eq!(
            layout(&mut app),
            ["[A]", "[B]", "[B/C]", "s1", "[Ungrouped]", "s2"]
        );
        // a session onto a header goes into that group
        drag(&mut app, 5, 0, false);
        assert_eq!(layout(&mut app), ["[A]", "s2", "[B]", "[B/C]", "s1"]);
        // a group onto a header goes inside it, with its sessions and notes
        drag(&mut app, 3, 0, false);
        assert_eq!(layout(&mut app), ["[A]", "s2", "[A/C]", "s1", "[B]"]);
        assert_eq!(app.config.group_notes["A/C"], "note");
        // at the left edge, above a header: a sibling of it, in front
        drag(&mut app, 2, 0, true);
        assert_eq!(layout(&mut app), ["[C]", "s1", "[A]", "s2", "[B]"]);
        // a group never goes inside itself; a click moves nothing
        drag(&mut app, 2, 3, false);
        assert!(app.message.contains("inside itself"), "{}", app.message);
        drag(&mut app, 1, 1, false);
        assert_eq!(layout(&mut app), ["[C]", "s1", "[A]", "s2", "[B]"]);
        // the whole group goes back inside
        drag(&mut app, 0, 2, false);
        assert_eq!(layout(&mut app), ["[A]", "s2", "[A/C]", "s1", "[B]"]);
        std::fs::remove_dir_all(dir).unwrap();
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
                name: "fix".into(),
                task: "fix\nthe bug".into(),
                group: None,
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
    fn quick_session_joins_focused_group() {
        let (mut app, dir) = app("quick", vec![session("a", "done")]);
        press(&mut app, KeyCode::Down); // a
        move_to(&mut app, "Work");
        press(&mut app, KeyCode::Up); // Work header
        chr(&mut app, 'i');
        app.paste("Login fix");
        let shift = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
        assert_eq!(app.key(shift), Effect::None);
        app.paste("do it");
        let effect = press(&mut app, KeyCode::Enter);
        assert_eq!(
            effect,
            Effect::Start {
                dir: norm("."),
                name: "Login fix".into(),
                task: "Login fix\ndo it".into(),
                group: Some("Work".into())
            }
        );
        app.receive(Msg::Started {
            group: Some("Work".into()),
            result: Ok("backgrounded · new1 extra".into()),
        });
        assert_eq!(
            app.config.assign.get("new1").map(String::as_str),
            Some("Work")
        );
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
        chr(&mut app, 'y');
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
    fn settings_toggle_and_pick_a_theme() {
        let (mut app, dir) = app("settings", vec![session("a", "done")]);
        chr(&mut app, '.');
        assert_eq!(app.settings, Some(Tab::General));
        chr(&mut app, ' '); // first line: alerts
        assert!(!app.config.notify);
        chr(&mut app, 't');
        chr(&mut app, 'j');
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.config.theme, "gruvbox");
        chr(&mut app, '.');
        assert_eq!(app.settings, None);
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
    fn deleting_a_group_asks_first() {
        let (mut app, dir) = app("x-ask", vec![session("a", "done")]);
        press(&mut app, KeyCode::Down);
        move_to(&mut app, "Work");
        press(&mut app, KeyCode::Up); // the Work header
        chr(&mut app, 'x');
        assert!(matches!(
            app.input,
            Some(Input {
                prompt: Prompt::DeleteGroup { sessions: 1, .. },
                ..
            })
        ));
        chr(&mut app, 'n'); // anything but y cancels
        assert!(app.input.is_none() && app.config.groups == ["Work"]);
        chr(&mut app, 'x');
        chr(&mut app, 'y');
        assert!(app.config.groups.is_empty());
        // an empty group asks too
        make_group(&mut app, "Empty");
        chr(&mut app, 'x');
        assert!(matches!(
            app.input,
            Some(Input {
                prompt: Prompt::DeleteGroup { .. },
                ..
            })
        ));
        chr(&mut app, 'n');
        assert_eq!(app.config.groups, ["Empty"]);
        // d deletes and stops the questions
        chr(&mut app, 'x');
        chr(&mut app, 'd');
        assert!(app.config.groups.is_empty() && !app.config.confirm_delete);
        make_group(&mut app, "Quiet");
        chr(&mut app, 'x');
        assert!(app.input.is_none() && app.config.groups.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn x_archives_a_session_and_restores_it_from_the_archive() {
        let (mut app, dir) = app(
            "x-session",
            vec![session("a", "done"), session("b", "done")],
        );
        press(&mut app, KeyCode::Down); // a
        chr(&mut app, 'x');
        assert_eq!(app.config.archived_sessions, ["a"]);
        assert_eq!(layout(&mut app), ["[Ungrouped]", "b"]);

        chr(&mut app, 'A');
        assert_eq!(layout(&mut app), ["[Ungrouped]", "a"]);
        press(&mut app, KeyCode::Down);
        chr(&mut app, 'x'); // in the archive x restores
        assert!(app.config.archived_sessions.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn archive_a_group_and_bring_it_back_where_it_was() {
        let (mut app, dir) = app("archive", vec![session("a", "done"), session("b", "done")]);
        press(&mut app, KeyCode::Down); // a
        move_to(&mut app, "Work");
        assert_eq!(layout(&mut app), ["[Work]", "a", "[Ungrouped]", "b"]);

        chr(&mut app, 'a'); // the cursor is on a session of Work: its group goes
        chr(&mut app, 'q'); // any other key cancels
        assert!(app.config.archived.is_empty() && app.input.is_none());
        chr(&mut app, 'a');
        chr(&mut app, 'y');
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
        chr(&mut app, 'y');
        assert_eq!(app.config.archived, ["Old"]);
        chr(&mut app, 'A');
        chr(&mut app, 'x');
        chr(&mut app, 'y');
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
        chr(&mut app, 'y');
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
    fn suggests_group_names() {
        let groups = [
            "Work".to_string(),
            "Work/Taxes".to_string(),
            "Writing".to_string(),
        ];
        assert_eq!(suggest("Wo", &groups, false).as_deref(), Some("Work"));
        assert_eq!(suggest("wo", &groups, false).as_deref(), Some("Work"));
        assert_eq!(suggest("Work", &groups, false), None, "already complete");
        assert_eq!(
            suggest("Work/Ta", &groups, false).as_deref(),
            Some("Work/Taxes")
        );
        assert_eq!(suggest("Wrtng", &groups, false), None, "too far off");
        assert_eq!(
            suggest("Wrting", &groups, false).as_deref(),
            Some("Writing")
        );
        assert_eq!(suggest("Un", &groups, true).as_deref(), Some(UNGROUPED));
        assert_eq!(suggest("Un", &groups, false), None);
        assert_eq!(suggest("zz", &groups, true), None);
    }

    #[test]
    fn groups_nest_describe_and_delete_together() {
        let (mut app, dir) = app("nest", vec![session("a", "done"), session("b", "done")]);
        press(&mut app, KeyCode::Down); // a
        move_to(&mut app, "Work/Taxes");
        assert_eq!(
            layout(&mut app),
            ["[Work]", "[Work/Taxes]", "a", "[Ungrouped]", "b"]
        );
        let rows = app.rows();
        assert_eq!((rows[1].depth, rows[1].label.as_str()), (1, "Taxes"));
        assert_eq!(app.config.groups, ["Work", "Work/Taxes"]);

        // folding the parent hides the child and still counts its session
        press(&mut app, KeyCode::Up); // Work/Taxes
        press(&mut app, KeyCode::Up); // Work
        press(&mut app, KeyCode::Enter);
        assert_eq!(layout(&mut app), ["[Work]", "[Ungrouped]", "b"]);
        assert_eq!(app.rows()[0].states, [("done".to_string(), 1)]);
        press(&mut app, KeyCode::Enter);

        // describe a group
        chr(&mut app, 'e');
        app.paste("money stuff");
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            app.config.group_notes.get("Work").map(String::as_str),
            Some("money stuff")
        );

        // Tab takes the suggestion while a new group is typed
        chr(&mut app, 'n');
        app.paste("wo");
        assert_eq!(app.suggestion().as_deref(), Some("Work"));
        press(&mut app, KeyCode::Tab);
        app.paste("/Home");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.config.groups, ["Work", "Work/Taxes", "Work/Home"]);

        // deleting the parent takes the groups inside along
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Up);
        chr(&mut app, 'x');
        chr(&mut app, 'y');
        assert!(app.config.groups.is_empty() && app.config.group_notes.is_empty());
        assert_eq!(layout(&mut app), ["[Ungrouped]", "a", "b"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_idle_session_flashes_without_toast_or_sound() {
        let (mut app, dir) = app("idle-alert", vec![session("a", "working")]);
        app.receive(Msg::Files(vec![session("a", "idle")]));
        assert_eq!(app.attention["a"].kind, Kind::Idle);
        assert!(app.toasts.is_empty() && !app.ring);
        std::fs::remove_dir_all(dir).unwrap();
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
