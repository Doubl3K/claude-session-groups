//! A dashboard for Claude Code sessions, grouped the way you choose.
//!
//! The UI thread only handles events and draws. Everything that waits on a disk
//! or a process (`data`) runs in background threads and reports over a channel.

mod app;
mod attach;
mod config;
mod data;
mod notify;
mod search;
mod ui;
mod update;

use std::io::{self, stdout};
use std::process::ExitCode;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use ratatui::DefaultTerminal;
use ratatui::crossterm::cursor::Show;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyCode, KeyEvent, KeyEventKind, KeyboardEnhancementFlags, MouseButton, MouseEventKind,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal;
use ratatui::layout::Rect;
use ratatui::widgets::ListState;

use app::{App, Effect};
use attach::Dock;
use data::{Msg, PreviewJob};

/// Lets Shift+Enter reach the task prompt; terminals without the protocol ignore it.
const KEYS: PushKeyboardEnhancementFlags =
    PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES);

fn main() -> ExitCode {
    let path = config::config_path();
    let app = match config::Config::load(&path) {
        Ok(cfg) => App::new(path, cfg),
        Err(e) => {
            eprintln!("{}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    };
    let result = ratatui::try_init().and_then(|mut terminal| {
        // the mouse is reported so that hovering a blinking row can stop it
        execute!(stdout(), EnableBracketedPaste, EnableMouseCapture, KEYS)?;
        run(&mut terminal, app)
    });
    let _ = execute!(
        stdout(),
        DisableBracketedPaste,
        DisableMouseCapture,
        PopKeyboardEnhancementFlags
    );
    ratatui::restore();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("claude-project-manager: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(terminal: &mut DefaultTerminal, mut app: App) -> io::Result<()> {
    let (tx, rx) = mpsc::channel();
    data::watch_files(tx.clone());
    data::poll_cli(tx.clone());
    update::watch(config::config_path(), tx.clone());
    let (jobs, jobs_rx) = mpsc::channel();
    data::watch_preview(jobs_rx, tx.clone());
    let mut asked: Option<PreviewJob> = None;
    // where the session rows were last drawn, to tell which one the mouse is over
    let mut rows_area = Rect::default();
    let mut list = ListState::default();
    let mut dirty = true;
    let mut last_tick = 0;
    loop {
        while let Ok(msg) = rx.try_recv() {
            app.receive(msg);
            dirty = true;
        }
        if std::mem::take(&mut app.ring) {
            notify::chime();
        }
        dirty |= settle_dock(&mut app);
        let now = data::now_ms();
        dirty |= app.expire(now);
        // Pac-Man, flashing rows and toasts move on a timer, but only while they exist.
        let tick = ui::tick(now);
        if tick != last_tick {
            last_tick = tick;
            dirty |= app.animating();
        }
        if dirty {
            let rows = app.rows();
            // the preview follows the cursor; the worker reads the file, not this thread
            let wanted = rows
                .get(app.index)
                .and_then(|row| row.session.as_ref())
                .map(|s| PreviewJob {
                    key: s.key.clone(),
                    transcript: s.transcript.clone(),
                    session_id: s.session_id.clone(),
                });
            if wanted != asked {
                let _ = jobs.send(wanted.clone());
                asked = wanted;
            }
            list.select((!rows.is_empty()).then_some(app.index));
            terminal.draw(|frame| rows_area = ui::draw(frame, &app, &rows, &mut list))?;
            dirty = false;
        }
        // Keys return at once; the timeout only bounds how late new data is shown.
        if !event::poll(Duration::from_millis(50))? {
            continue;
        }
        let event = event::read()?;
        if let Event::Mouse(mouse) = &event {
            let at = ui::row_at(rows_area, list.offset(), mouse.column, mouse.row);
            // the left quarter of a group header: a dragged group goes above it
            let left = mouse.column < rows_area.x + rows_area.width / 4;
            let rows = app.rows();
            let handled = match mouse.kind {
                // a mouse that moves sends many events; redraw only when one matters
                MouseEventKind::Moved => {
                    if let Some(i) = at {
                        dirty |= app.hover(&rows, i);
                    }
                    true
                }
                _ if app.dock_focus => false,
                MouseEventKind::Down(MouseButton::Left) => {
                    app.mouse_down(&rows, at);
                    dirty = true;
                    true
                }
                MouseEventKind::Drag(MouseButton::Left) => {
                    dirty |= app.mouse_drag(&rows, at, left);
                    true
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    app.mouse_up(&rows);
                    dirty = true;
                    true
                }
                _ => false,
            };
            if handled {
                continue;
            }
        }
        dirty = true;
        if app.dock_focus {
            if let Some(dock) = &mut app.dock {
                match &event {
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        app.dock_focus = dock.key(*key);
                    }
                    Event::Paste(text) => dock.paste(text),
                    _ => {}
                }
            }
            continue;
        }
        let effect = match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => app.key(key),
            Event::Paste(text) => {
                app.paste(&text);
                Effect::None
            }
            // with the mouse reported, the terminal no longer turns the wheel into arrows
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::ScrollUp => app.key(KeyEvent::from(KeyCode::Up)),
                MouseEventKind::ScrollDown => app.key(KeyEvent::from(KeyCode::Down)),
                _ => Effect::None,
            },
            _ => Effect::None,
        };
        match effect {
            Effect::None => {}
            Effect::Quit => return Ok(()),
            Effect::Attach(id) => {
                let size = terminal::size()?;
                match ui::dock_size(size).filter(|_| app.config.dock) {
                    Some(_) if app.dock.as_ref().is_some_and(|d| d.id == id) => {
                        app.dock_focus = true;
                    }
                    Some(size) => match Dock::open(&id, size, tx.clone()) {
                        Ok(dock) => {
                            app.dock = Some(dock);
                            app.dock_focus = true;
                        }
                        Err(e) => app.message = format!("attach failed: {e}"),
                    },
                    None => app.message = attach(terminal, &id)?,
                }
            }
            Effect::Remove { id, key, name } => {
                let tx = tx.clone();
                thread::spawn(move || {
                    let result = data::remove(&id);
                    let _ = tx.send(Msg::Removed { key, name, result });
                });
            }
            Effect::Start {
                dir,
                name,
                task,
                group,
            } => {
                let tx = tx.clone();
                thread::spawn(move || {
                    let result = data::start(&dir, &name, &task);
                    let _ = tx.send(Msg::Started { group, result });
                });
            }
        }
    }
}

/// Keeps the docked session in step with the dashboard: closed when it ended, when the
/// cursor moved to another row or the terminal got too narrow, resized with the pane.
/// True when something changed on screen.
fn settle_dock(app: &mut App) -> bool {
    if app.dock.is_none() {
        return false;
    }
    let size = terminal::size().ok().and_then(ui::dock_size);
    let rows = app.rows();
    let cursor_id = rows
        .get(app.index)
        .and_then(|r| r.session.as_ref())
        .and_then(|s| s.id.clone());
    let Some(dock) = &mut app.dock else {
        return false;
    };
    let on_it = cursor_id.as_deref() == Some(dock.id.as_str());
    if dock.finished() {
        app.message = dock.failure();
    } else if let Some(size) = size
        && (on_it || app.dock_focus)
    {
        let before = dock.size();
        dock.resize(size);
        return before != size;
    }
    app.dock = None;
    app.dock_focus = false;
    true
}

/// Hands the terminal to the session and takes it back afterwards. Raw mode and the
/// alternate screen stay on, so the terminal behind the dashboard is never shown:
/// `attach` reads the keys itself so it can catch ← (see its module docs).
fn attach(terminal: &mut DefaultTerminal, id: &str) -> io::Result<String> {
    execute!(
        stdout(),
        DisableBracketedPaste,
        DisableMouseCapture,
        PopKeyboardEnhancementFlags,
        Show
    )?;
    let result = attach::run(id);
    execute!(stdout(), EnableBracketedPaste, EnableMouseCapture, KEYS)?;
    terminal.clear()?;
    Ok(result.unwrap_or_else(|e| format!("attach failed: {e}")))
}
