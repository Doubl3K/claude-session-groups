//! A dashboard for Claude Code sessions, grouped the way you choose.
//!
//! The UI thread only handles events and draws. Everything that waits on a disk
//! or a process (`data`) runs in background threads and reports over a channel.

mod app;
mod attach;
mod config;
mod data;
mod notify;
mod ui;

use std::io::{self, stdout};
use std::process::ExitCode;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use ratatui::DefaultTerminal;
use ratatui::crossterm::cursor::Show;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyEventKind,
};
use ratatui::crossterm::execute;
use ratatui::widgets::ListState;

use app::{App, Effect};
use data::Msg;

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
        execute!(stdout(), EnableBracketedPaste)?;
        run(&mut terminal, app)
    });
    let _ = execute!(stdout(), DisableBracketedPaste);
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
    let mut list = ListState::default();
    let mut dirty = true;
    loop {
        while let Ok(msg) = rx.try_recv() {
            app.receive(msg);
            for alert in app.alerts.drain(..) {
                notify::send(&alert.title, &alert.body, alert.toast, alert.sound);
            }
            dirty = true;
        }
        if dirty {
            let rows = app.rows();
            list.select((!rows.is_empty()).then_some(app.index));
            terminal.draw(|frame| ui::draw(frame, &app, &rows, &mut list))?;
            dirty = false;
        }
        // Keys return at once; the timeout only bounds how late new data is shown.
        if !event::poll(Duration::from_millis(50))? {
            continue;
        }
        dirty = true;
        let effect = match event::read()? {
            Event::Key(key) if key.kind != KeyEventKind::Release => app.key(key),
            Event::Paste(text) => {
                app.paste(&text);
                Effect::None
            }
            _ => Effect::None,
        };
        match effect {
            Effect::None => {}
            Effect::Quit => return Ok(()),
            Effect::Attach(id) => app.message = attach(terminal, &id)?,
            Effect::Start { dir, task } => {
                let tx = tx.clone();
                thread::spawn(move || {
                    let _ = tx.send(Msg::Started(data::start(&dir, &task)));
                });
            }
        }
    }
}

/// Hands the terminal to the session and takes it back afterwards. Raw mode and the
/// alternate screen stay on, so the terminal behind the dashboard is never shown:
/// `attach` reads the keys itself so it can catch ← (see its module docs).
fn attach(terminal: &mut DefaultTerminal, id: &str) -> io::Result<String> {
    execute!(stdout(), DisableBracketedPaste, Show)?;
    let result = attach::run(id);
    execute!(stdout(), EnableBracketedPaste)?;
    terminal.clear()?;
    Ok(result.unwrap_or_else(|e| format!("attach failed: {e}")))
}
