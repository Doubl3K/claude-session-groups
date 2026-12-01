//! Drawing only. The look follows LazyVim: rounded panels, the Tokyo Night colours,
//! a statusline with a mode pill, and popups for prompts and the key list.
//!
//! Only plain Unicode symbols are used, so no Nerd Font is needed.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Margin, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{
    Block, BorderType, Clear, List, ListItem, ListState, Paragraph, Scrollbar,
    ScrollbarOrientation, ScrollbarState, Wrap,
};

use crate::app::{App, Input, Prompt, Row, UNGROUPED};
use crate::config::short;
use crate::data::{Session, label, now_ms};

const FG: Color = Color::Rgb(0xc0, 0xca, 0xf5);
const MUTED: Color = Color::Rgb(0x73, 0x7a, 0xa2);
const FAINT: Color = Color::Rgb(0x56, 0x5f, 0x89);
const BORDER: Color = Color::Rgb(0x3b, 0x42, 0x61);
const SELECTION: Color = Color::Rgb(0x28, 0x34, 0x57);
const BAR: Color = Color::Rgb(0x16, 0x16, 0x1e);
const DARK: Color = Color::Rgb(0x1a, 0x1b, 0x26);
const BLUE: Color = Color::Rgb(0x7a, 0xa2, 0xf7);
const CYAN: Color = Color::Rgb(0x7d, 0xcf, 0xff);
const GREEN: Color = Color::Rgb(0x9e, 0xce, 0x6a);
const YELLOW: Color = Color::Rgb(0xe0, 0xaf, 0x68);
const MAGENTA: Color = Color::Rgb(0xbb, 0x9a, 0xf7);
const RED: Color = Color::Rgb(0xf7, 0x76, 0x8e);

/// Below this width the preview would squeeze the list, so it is left out.
const PREVIEW_MIN_WIDTH: u16 = 100;
const PREVIEW_CHARS: usize = 800;
/// Gutter, tree guide, icon and state label in front of a session name.
const PREFIX: usize = 19;
/// Space after the name for the age column.
const AGE_COLUMN: usize = 6;

const KEYS: &[(&str, &str)] = &[
    ("↑ ↓  j k", "Move"),
    ("Enter  Space", "Open a session · fold a group"),
    ("n", "New group (just a name)"),
    ("m", "Move the session into a group"),
    ("J  K", "Move the group down · up"),
    ("x", "Delete the group (sessions stay)"),
    ("Ctrl+H  ⌫", "Hide the session"),
    ("H", "Show all hidden sessions"),
    ("c", "New session (asks for a directory)"),
    ("N  S", "Toggle notifications · sound"),
    ("?", "This list"),
    ("q", "Quit"),
    ("← Ctrl+Z", "In a session: back here"),
];

pub fn draw(frame: &mut Frame, app: &App, rows: &[Row], list: &mut ListState) {
    let area = frame.area();
    let [body, status] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
    let now = now_ms();

    let (list_area, preview) = if body.width >= PREVIEW_MIN_WIDTH {
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(58), Constraint::Percentage(42)])
                .areas(body);
        (left, Some(right))
    } else {
        (body, None)
    };
    draw_list(frame, app, rows, list, list_area, now);
    if let Some(preview) = preview {
        draw_preview(frame, app, rows.get(app.index), preview, now);
    }
    draw_status(frame, app, rows.len(), status);
    if app.help {
        draw_help(frame, area);
    }
    if let Some(input) = &app.input {
        draw_prompt(frame, input, area);
    }
}

fn panel(title: String, color: Color, focused: bool) -> Block<'static> {
    let border = if focused { BLUE } else { BORDER };
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(border))
        .title(Line::from(Span::styled(
            format!(" {title} "),
            Style::new().fg(color).bold(),
        )))
}

fn draw_list(
    frame: &mut Frame,
    app: &App,
    rows: &[Row],
    list: &mut ListState,
    area: Rect,
    now: u64,
) {
    let sessions = rows.iter().filter(|r| r.session.is_some()).count();
    let block = panel("Sessions".into(), BLUE, true).title_top(
        Line::from(Span::styled(
            format!(" {sessions} "),
            Style::new().fg(MUTED),
        ))
        .right_aligned(),
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if rows.is_empty() {
        let text = if app.listed {
            vec![
                Line::from("No sessions yet").fg(MUTED),
                Line::from(""),
                Line::from("n  new group    c  new session").fg(FAINT),
            ]
        } else {
            vec![Line::from("Loading…").fg(MUTED)]
        };
        let [middle] = Layout::vertical([Constraint::Length(text.len() as u16)])
            .flex(Flex::Center)
            .areas(inner);
        frame.render_widget(Paragraph::new(text).alignment(Alignment::Center), middle);
        return;
    }

    let width = usize::from(inner.width);
    let items = rows
        .iter()
        .enumerate()
        .map(|(i, row)| ListItem::new(line(app, row, rows.get(i + 1), i == app.index, width, now)));
    frame.render_stateful_widget(
        List::new(items).highlight_style(Style::new().bg(SELECTION)),
        inner,
        list,
    );
    if rows.len() > usize::from(inner.height) {
        let bar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .track_symbol(None)
            .thumb_symbol("▐")
            .thumb_style(Style::new().fg(FAINT));
        let mut state = ScrollbarState::new(rows.len()).position(app.index);
        frame.render_stateful_widget(bar, area.inner(Margin::new(0, 1)), &mut state);
    }
}

/// Icon and colour for a session state.
fn state_look(state: &str) -> (&'static str, Color) {
    match state {
        "working" => ("●", YELLOW),
        "blocked" => ("◆", MAGENTA),
        "done" => ("✓", GREEN),
        "failed" => ("✗", RED),
        "stopped" => ("○", FAINT),
        _ => ("◌", FAINT),
    }
}

fn line(
    app: &App,
    row: &Row,
    next: Option<&Row>,
    selected: bool,
    width: usize,
    now: u64,
) -> Line<'static> {
    let Some(s) = &row.session else {
        return header(app, row, selected);
    };
    let warm = s.warm(now);
    // a bar marks the cursor; a green tick in the gutter marks a warm session
    let gutter = if selected {
        Span::styled("▌", Style::new().fg(BLUE))
    } else if warm {
        Span::styled("▎", Style::new().fg(GREEN))
    } else {
        Span::raw(" ")
    };
    let last = next.is_none_or(|r| r.session.is_none());
    let guide = Span::styled(if last { " ╰─ " } else { " ├─ " }, Style::new().fg(FAINT));
    let (icon, color) = state_look(&s.state);
    let label_style = match s.state.as_str() {
        "working" => Style::new().fg(YELLOW),
        "blocked" => Style::new().fg(MAGENTA).bold(),
        "failed" => Style::new().fg(RED),
        "done" => Style::new().fg(MUTED),
        _ => Style::new().fg(FAINT),
    };
    let name_style = if warm {
        Style::new().fg(FG).bold()
    } else {
        Style::new().fg(MUTED)
    };
    let tag = if s.interactive { " [interactive]" } else { "" };
    let room = width.saturating_sub(PREFIX + AGE_COLUMN);
    let name = fit(&s.name, room.saturating_sub(tag.len()));
    let used = Line::from(format!("{name}{tag}")).width();
    Line::from(vec![
        gutter,
        guide,
        Span::styled(icon, Style::new().fg(color)),
        Span::raw(" "),
        Span::styled(format!("{:<11} ", label(&s.state)), label_style),
        Span::styled(name, name_style),
        Span::styled(tag, Style::new().fg(FAINT)),
        Span::raw(" ".repeat(room.saturating_sub(used))),
        Span::styled(
            format!(" {:>4} ", age(now, s.active)),
            Style::new().fg(FAINT),
        ),
    ])
}

fn header(app: &App, row: &Row, selected: bool) -> Line<'static> {
    let folded = app.config.collapsed.contains(&row.group);
    let color = if row.group == UNGROUPED { MUTED } else { BLUE };
    let total: usize = row.states.iter().map(|(_, n)| n).sum();
    let mut spans = vec![
        if selected {
            Span::styled("▌", Style::new().fg(BLUE))
        } else {
            Span::raw(" ")
        },
        Span::styled(if folded { " ▸ " } else { " ▾ " }, Style::new().fg(FAINT)),
        Span::styled(row.group.clone(), Style::new().fg(color).bold()),
    ];
    if total == 0 {
        spans.push(Span::styled("  empty", Style::new().fg(FAINT).italic()));
    }
    for (state, n) in &row.states {
        let (icon, color) = state_look(state);
        spans.push(Span::raw("  "));
        spans.push(Span::styled(icon, Style::new().fg(color)));
        spans.push(Span::styled(format!(" {n}"), Style::new().fg(MUTED)));
    }
    Line::from(spans)
}

/// `text` cut to `width` columns, ending in "…" when it did not fit.
fn fit(text: &str, width: usize) -> String {
    if Line::from(text).width() <= width {
        return text.into();
    }
    let mut out = String::new();
    for c in text.chars() {
        let next = format!("{out}{c}");
        if Line::from(next.as_str()).width() > width.saturating_sub(1) {
            break;
        }
        out = next;
    }
    out.push('…');
    out
}

/// "now", "5m", "3h" or "2d" since `then`; empty when unknown.
fn age(now: u64, then: u64) -> String {
    if then == 0 {
        return String::new();
    }
    let secs = now.saturating_sub(then) / 1000;
    match secs {
        0..60 => "now".into(),
        60..3600 => format!("{}m", secs / 60),
        3600..86400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86400),
    }
}

fn draw_preview(frame: &mut Frame, app: &App, row: Option<&Row>, area: Rect, now: u64) {
    let title = match row {
        Some(Row {
            session: Some(s), ..
        }) => s.name.clone(),
        Some(row) => row.group.clone(),
        None => String::new(),
    };
    let title = fit(&title, usize::from(area.width).saturating_sub(6));
    let text = row.map_or_else(Text::default, |row| preview_text(app, row, now));
    let pane = Paragraph::new(text)
        .wrap(Wrap { trim: true })
        .block(panel(title, MUTED, false));
    frame.render_widget(pane, area);
}

fn field(name: &str, value: Vec<Span<'static>>) -> Line<'static> {
    let mut spans = vec![Span::styled(format!(" {name:<6}"), Style::new().fg(FAINT))];
    spans.extend(value);
    Line::from(spans)
}

fn plain(text: String) -> Span<'static> {
    Span::styled(text, Style::new().fg(FG))
}

fn preview_text(app: &App, row: &Row, now: u64) -> Text<'static> {
    let Some(s) = &row.session else {
        let mut lines = vec![Line::from("")];
        for (state, n) in &row.states {
            let (icon, color) = state_look(state);
            lines.push(field(
                "",
                vec![
                    Span::styled(icon, Style::new().fg(color)),
                    plain(format!(" {n} {}", label(state))),
                ],
            ));
        }
        if row.states.is_empty() {
            lines.push(Line::from(" empty").fg(FAINT).italic());
        }
        lines.push(Line::from(""));
        lines.push(Line::from(" Enter  fold").fg(FAINT));
        if row.group != UNGROUPED {
            lines.push(Line::from(" J K    reorder").fg(FAINT));
            lines.push(Line::from(" x      delete group").fg(FAINT));
        }
        return Text::from(lines);
    };
    Text::from(session_lines(app, row, s, now))
}

fn session_lines(app: &App, row: &Row, s: &Session, now: u64) -> Vec<Line<'static>> {
    let (icon, color) = state_look(&s.state);
    let warmth = match (s.warm(now), s.active) {
        (true, _) => Span::styled(" · warm, context cached", Style::new().fg(GREEN)),
        (false, 0) => Span::styled(" · cold", Style::new().fg(FAINT)),
        (false, then) => Span::styled(
            format!(" · cold, last active {} ago", age(now, then)),
            Style::new().fg(FAINT),
        ),
    };
    let mut lines = vec![
        Line::from(""),
        field(
            "state",
            vec![
                Span::styled(icon, Style::new().fg(color)),
                plain(format!(" {}", label(&s.state))),
                warmth,
            ],
        ),
        field(
            "group",
            vec![Span::styled(row.group.clone(), Style::new().fg(BLUE))],
        ),
        field("dir", vec![plain(short(&s.cwd))]),
        field(
            "id",
            vec![plain(s.id.clone().unwrap_or_else(|| "interactive".into()))],
        ),
    ];
    if app.config.hidden.contains(&s.key) {
        lines.push(field(
            "",
            vec![Span::styled("hidden", Style::new().fg(YELLOW))],
        ));
    }
    if !s.detail.is_empty() {
        lines.push(Line::from(""));
        let detail: String = s.detail.chars().take(PREVIEW_CHARS).collect();
        lines.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(detail, Style::new().fg(MUTED)),
        ]));
    }
    lines
}

fn draw_status(frame: &mut Frame, app: &App, total: usize, area: Rect) {
    let (mode, bg) = if app.help {
        (" HELP ", MAGENTA)
    } else if app.input.is_some() {
        (" INPUT ", GREEN)
    } else {
        (" NORMAL ", BLUE)
    };
    let toggle = |name: &'static str, on: bool| {
        if on {
            Span::styled(name, Style::new().fg(GREEN))
        } else {
            Span::styled(
                name,
                Style::new().fg(FAINT).add_modifier(Modifier::CROSSED_OUT),
            )
        }
    };
    let mut left = vec![
        Span::styled(mode, Style::new().fg(DARK).bg(bg).bold()),
        Span::raw("  "),
        toggle("notify", app.config.notify),
        Span::raw("  "),
        toggle("sound", app.config.sound),
    ];
    if !app.config.hidden.is_empty() {
        left.push(Span::styled(
            format!("  {} hidden", app.config.hidden.len()),
            Style::new().fg(YELLOW),
        ));
    }
    let (text, color) = if app.error.is_empty() {
        (app.message.as_str(), FG)
    } else {
        (app.error.as_str(), RED)
    };
    if !text.is_empty() {
        left.push(Span::styled(format!("  {text}"), Style::new().fg(color)));
    }
    let position = if total == 0 {
        String::new()
    } else {
        format!(" {}/{total} ", app.index + 1)
    };
    let right = Line::from(vec![
        Span::styled(position, Style::new().fg(FG).bg(SELECTION)),
        Span::styled(" ? help ", Style::new().fg(MUTED)),
    ])
    .right_aligned();
    frame.render_widget(
        Paragraph::new(Line::from(left)).style(Style::new().bg(BAR)),
        area,
    );
    frame.render_widget(Paragraph::new(right), area);
}

/// A rectangle of the given size in the middle of `area`.
fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let [row] = Layout::vertical([Constraint::Length(height.min(area.height))])
        .flex(Flex::Center)
        .areas(area);
    let [cell] = Layout::horizontal([Constraint::Length(width.min(area.width))])
        .flex(Flex::Center)
        .areas(row);
    cell
}

fn popup_block(title: String, color: Color) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(color))
        .style(Style::new().bg(BAR))
        .title(Line::from(Span::styled(
            format!(" {title} "),
            Style::new().fg(color).bold(),
        )))
}

fn draw_help(frame: &mut Frame, area: Rect) {
    let rect = centered(area, 58, KEYS.len() as u16 + 2);
    let lines: Vec<Line> = KEYS
        .iter()
        .map(|(key, what)| {
            Line::from(vec![
                Span::styled(format!(" {key:<14}"), Style::new().fg(YELLOW).bold()),
                Span::styled(*what, Style::new().fg(FG)),
            ])
        })
        .collect();
    let block = popup_block("Keys".into(), MAGENTA).title_bottom(
        Line::from(Span::styled(" any key closes ", Style::new().fg(FAINT))).right_aligned(),
    );
    frame.render_widget(Clear, rect);
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

fn draw_prompt(frame: &mut Frame, input: &Input, area: Rect) {
    let (title, completes) = match &input.prompt {
        Prompt::NewGroup => ("New group".to_string(), false),
        Prompt::Move { .. } => ("Move to group".to_string(), true),
        Prompt::StartDir => ("Directory for the new session".to_string(), true),
        Prompt::Task { dir } => (format!("Task in {}", short(dir)), false),
    };
    let hint = if completes {
        " Tab complete · Enter ok · Esc cancel "
    } else {
        " Enter ok · Esc cancel "
    };
    let rect = centered(area, 64, 3);
    let block = popup_block(title, CYAN)
        .title_bottom(Line::from(Span::styled(hint, Style::new().fg(FAINT))).right_aligned());
    let inner = block.inner(rect);
    // show the end of a line that is too long
    let mut shown = format!(" {}", input.text);
    while !shown.is_empty() && Line::from(shown.as_str()).width() >= usize::from(inner.width) {
        shown.remove(0);
    }
    let end = Line::from(shown.as_str()).width() as u16;
    frame.render_widget(Clear, rect);
    frame.render_widget(block, rect);
    frame.render_widget(Line::from(Span::styled(shown, Style::new().fg(FG))), inner);
    frame.set_cursor_position((inner.x + end, inner.y));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::data::Msg;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{KeyCode, KeyEvent};

    #[test]
    fn ages() {
        assert_eq!(age(1_000_000, 0), "");
        assert_eq!(age(1_000_000, 990_000), "now");
        assert_eq!(age(1_000_000, 1_000_000 - 5 * 60_000), "5m");
        assert_eq!(age(100_000_000, 100_000_000 - 3 * 3_600_000), "3h");
        assert_eq!(age(1_000_000_000, 1_000_000_000 - 2 * 86_400_000), "2d");
    }

    #[test]
    fn fits_text_to_a_width() {
        assert_eq!(fit("short", 10), "short");
        assert_eq!(fit("a long session name", 8), "a long …");
        assert_eq!(fit("anything", 0), "…");
    }

    fn sample() -> App {
        let path = std::env::temp_dir().join(format!("cp-ui-{}.json", std::process::id()));
        let mut app = App::new(path, Config::default());
        let sessions = ["working", "blocked", "done", "failed", "stopped"]
            .iter()
            .enumerate()
            .map(|(i, state)| Session {
                id: Some(format!("id{i}")),
                key: format!("id{i}"),
                name: format!("session number {i} with a rather long descriptive name"),
                cwd: "/home/x/project".into(),
                state: (*state).into(),
                detail: "what it was asked to do ".repeat(20),
                active: now_ms(),
                ..Default::default()
            })
            .collect();
        app.receive(Msg::Files(sessions));
        app
    }

    fn render(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let rows = app.rows();
        let mut list = ListState::default();
        list.select((!rows.is_empty()).then_some(app.index));
        terminal
            .draw(|frame| draw(frame, app, &rows, &mut list))
            .unwrap();
        terminal.backend().to_string()
    }

    #[test]
    fn draws_at_every_size_without_panicking() {
        for (w, h) in [(1, 1), (10, 3), (30, 6), (80, 24), (140, 40), (300, 10)] {
            let mut app = sample();
            render(&mut app, w, h);
            app.help = true;
            render(&mut app, w, h);
            app.help = false;
            app.input = Some(Input {
                prompt: Prompt::NewGroup,
                text: "a very long group name ".repeat(10),
            });
            render(&mut app, w, h);
        }
        let path = std::env::temp_dir().join("cp-ui-empty.json");
        render(&mut App::new(path, Config::default()), 80, 24);
    }

    #[test]
    fn shows_groups_states_and_the_preview() {
        let mut app = sample();
        let screen = render(&mut app, 140, 24);
        for expected in [
            "Sessions",
            "Ungrouped",
            "needs input",
            "session number 0",
            "NORMAL",
            "? help",
            "1/6",
        ] {
            assert!(
                screen.contains(expected),
                "missing {expected:?} in\n{screen}"
            );
        }
        // the cursor starts on the group header; one step down shows a session
        app.key(KeyEvent::from(KeyCode::Down));
        let screen = render(&mut app, 140, 24);
        for expected in ["state", "warm, context cached", "/home/x/project", "2/6"] {
            assert!(
                screen.contains(expected),
                "missing {expected:?} in\n{screen}"
            );
        }
        app.help = true;
        assert!(render(&mut app, 140, 24).contains("any key closes"));
    }
}
