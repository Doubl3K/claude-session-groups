//! Drawing only. The look follows LazyVim: rounded panels, the Tokyo Night colours,
//! a statusline with a mode pill, and popups for prompts and the key list.
//!
//! Only plain Unicode symbols are used, so no Nerd Font is needed.

use std::sync::atomic::{AtomicUsize, Ordering};

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Margin, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{
    Block, BorderType, Clear, List, ListItem, ListState, Paragraph, Scrollbar,
    ScrollbarOrientation, ScrollbarState,
};

use crate::app::{
    ACTIVE, App, Input, Kind, Prompt, Row, TOASTS_SHOWN, Tab, UNGROUPED, not_a_group, on_off,
};
use crate::attach::Dock;
use crate::config::short;
use crate::data::{Message, PREVIEW_MESSAGES, Role, Session, label, now_ms};

/// Colours in the order of the functions below.
pub const THEMES: &[(&str, [u32; 14])] = &[
    (
        "tokyo-night",
        [
            0xc0caf5, 0x737aa2, 0x565f89, 0x3b4261, 0x283457, 0x16161e, 0x1a1b26, 0x7aa2f7,
            0x7dcfff, 0x9ece6a, 0xe0af68, 0xbb9af7, 0xf7768e, 0xf5f5f5,
        ],
    ),
    (
        "gruvbox",
        [
            0xebdbb2, 0xa89984, 0x7c6f64, 0x504945, 0x3c3836, 0x1d2021, 0x282828, 0x83a598,
            0x8ec07c, 0xb8bb26, 0xfabd2f, 0xd3869b, 0xfb4934, 0xfbf1c7,
        ],
    ),
    (
        "nord",
        [
            0xd8dee9, 0x8f9bb3, 0x616e88, 0x434c5e, 0x3b4252, 0x242933, 0x2e3440, 0x81a1c1,
            0x88c0d0, 0xa3be8c, 0xebcb8b, 0xb48ead, 0xbf616a, 0xeceff4,
        ],
    ),
];

static THEME: AtomicUsize = AtomicUsize::new(0);

/// Unknown names fall back to the first theme.
fn set_theme(name: &str) {
    THEME.store(
        THEMES.iter().position(|t| t.0 == name).unwrap_or(0),
        Ordering::Relaxed,
    );
}

fn color(i: usize) -> Color {
    let rgb = THEMES[THEME.load(Ordering::Relaxed)].1[i];
    Color::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

#[allow(non_snake_case)]
fn FG() -> Color {
    color(0)
}
#[allow(non_snake_case)]
fn MUTED() -> Color {
    color(1)
}
#[allow(non_snake_case)]
fn FAINT() -> Color {
    color(2)
}
#[allow(non_snake_case)]
fn BORDER() -> Color {
    color(3)
}
#[allow(non_snake_case)]
fn SELECTION() -> Color {
    color(4)
}
#[allow(non_snake_case)]
fn BAR() -> Color {
    color(5)
}
#[allow(non_snake_case)]
fn DARK() -> Color {
    color(6)
}
#[allow(non_snake_case)]
fn BLUE() -> Color {
    color(7)
}
#[allow(non_snake_case)]
fn CYAN() -> Color {
    color(8)
}
#[allow(non_snake_case)]
fn GREEN() -> Color {
    color(9)
}
#[allow(non_snake_case)]
fn YELLOW() -> Color {
    color(10)
}
#[allow(non_snake_case)]
fn MAGENTA() -> Color {
    color(11)
}
#[allow(non_snake_case)]
fn RED() -> Color {
    color(12)
}
#[allow(non_snake_case)]
fn WHITE() -> Color {
    color(13)
}

/// One animation step; what moves counts them (see `PAC_TICKS`, `FLASH_TICKS`).
const TICK_MS: u64 = 90;
const FLASH_TICKS: u64 = 5;
/// Pac-Man moves one cell every this many ticks: 180 ms, a calm walk.
const PAC_TICKS: u64 = 2;

/// The animation step at `now` (unix milliseconds).
pub fn tick(now: u64) -> u64 {
    now / TICK_MS
}

/// The word Pac-Man eats; with the icon cell and the gap before it, nine cells.
const WORD: &str = "working";
const PAC_RIGHT: char = 'C';
const PAC_LEFT: char = 'Ɔ';
const PAC_SHUT: char = 'O';
/// Columns the icon, gap and label take together: 1 + 1 + 11 + 1.
const STATE_COLUMNS: usize = 14;

/// Below this width the preview would squeeze the list, so it is left out.
const PREVIEW_MIN_WIDTH: u16 = 100;
const PREVIEW_CHARS: usize = 800;
/// Gutter, tree guide, icon and state label in front of a session name.
const PREFIX: usize = 19;
/// Space after the name for the age column.
const AGE_COLUMN: usize = 6;

const KEYS: &[(&str, &str)] = &[
    ("↑ ↓  j k", "Move"),
    ("Enter  Space  →", "Open a session · fold a group"),
    ("Ctrl+F", "Search names, tags, groups, descriptions"),
    ("n", "New group; a/b puts b inside a, Tab completes"),
    ("m", "Move the session into a group"),
    ("Mouse drag", "Onto a group: into it · left edge: above it"),
    ("J  K", "Move the group down · up"),
    ("x", "Archive session · delete group (always asks)"),
    ("a  A", "Archive · restore the group · show the archive"),
    ("Ctrl+H  ⌫", "Hide the session"),
    ("H", "Show all hidden sessions"),
    ("z", "Fold all groups but Active · open them again"),
    ("Z", "Fold all but Active · back to the folds from before"),
    ("w", "Show · hide Active: sessions of the last hour, on top"),
    (
        "r  t  e",
        "Rename · tag · describe the session (e: group too)",
    ),
    ("d", "Remove the session for good (asks first)"),
    ("c", "New session (asks for a directory)"),
    ("i", "New session in this group, here: type the task"),
    ("N  S", "Toggle alerts (toast, flash) · sound"),
    ("p", "Open sessions in the info pane · or full screen"),
    (".", "Settings: general · themes"),
    (
        "U",
        "Toggle auto-update (installs new versions; restart to use)",
    ),
    ("?", "This list"),
    ("q", "Quit"),
    ("← Ctrl+Z", "In a session: back here"),
    ("Shift+Esc", "In a session: back here, keep typed text"),
];

/// Draws everything and returns the rectangle the session rows occupy, which the
/// mouse handling needs.
pub fn draw(frame: &mut Frame, app: &App, rows: &[Row], list: &mut ListState) -> Rect {
    draw_at(frame, app, rows, list, now_ms())
}

fn draw_at(frame: &mut Frame, app: &App, rows: &[Row], list: &mut ListState, now: u64) -> Rect {
    set_theme(&app.config.theme);
    let area = frame.area();
    // a text prompt gets its own line above the status bar, like Claude Code's input
    let typing = match &app.input {
        Some(Input {
            prompt: Prompt::Task { .. },
            text,
        }) => task_height(text, area),
        Some(i) => u16::from(!is_confirm(&i.prompt)),
        None => 0,
    };
    let [body, line, status] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(typing),
        Constraint::Length(1),
    ])
    .areas(area);
    let step = tick(now);

    let (list_area, preview) = split(body);
    let rows_area = draw_list(frame, app, rows, list, list_area, (now, step));
    if let Some(preview) = preview {
        match &app.dock {
            Some(dock) => draw_dock(frame, dock, app.dock_focus, rows.get(app.index), preview),
            None => draw_preview(frame, app, rows.get(app.index), preview, now),
        }
    }
    draw_status(frame, app, rows.len(), status);
    draw_toasts(frame, app, body, now);
    if app.help {
        draw_help(frame, area);
    }
    if let Some(tab) = app.settings {
        draw_settings(frame, app, tab, area);
    }
    if let Some(input) = &app.input {
        draw_prompt(frame, input, app.suggestion().as_deref(), area, line);
    }
    rows_area
}

/// The list and, on a wide enough terminal, the info pane beside it.
fn split(body: Rect) -> (Rect, Option<Rect>) {
    if body.width < PREVIEW_MIN_WIDTH {
        return (body, None);
    }
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(58), Constraint::Percentage(42)]).areas(body);
    (left, Some(right))
}

/// Columns and rows a docked session gets on a terminal of `size`; none when the
/// terminal is too narrow for an info pane.
pub fn dock_size((width, height): (u16, u16)) -> Option<(u16, u16)> {
    let body = Rect::new(0, 0, width, height.saturating_sub(1));
    let pane = split(body).1?;
    let inner = Block::bordered().inner(pane);
    (inner.width > 0 && inner.height > 0).then_some((inner.width, inner.height))
}

/// A session running inside the info pane: its screen, cell by cell.
fn draw_dock(frame: &mut Frame, dock: &Dock, focused: bool, row: Option<&Row>, area: Rect) {
    let name = row
        .and_then(|r| r.session.as_ref())
        .map_or("", |s| s.name.as_str());
    let hint = if focused { " · ← back" } else { "" };
    let title = fit(
        &format!("{name}{hint}"),
        usize::from(area.width).saturating_sub(6),
    );
    let block = panel(
        title,
        if focused { BLUE() } else { MUTED() },
        if focused { BLUE() } else { BORDER() },
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let parser = dock.screen();
    let screen = parser.screen();
    let (rows, cols) = screen.size();
    for y in 0..inner.height.min(rows) {
        for x in 0..inner.width.min(cols) {
            let Some(cell) = screen.cell(y, x).filter(|c| !c.is_wide_continuation()) else {
                continue;
            };
            let text = cell.contents();
            let mut style = Style::new()
                .fg(vt_color(cell.fgcolor()))
                .bg(vt_color(cell.bgcolor()));
            for (on, m) in [
                (cell.bold(), Modifier::BOLD),
                (cell.italic(), Modifier::ITALIC),
                (cell.underline(), Modifier::UNDERLINED),
                (cell.inverse(), Modifier::REVERSED),
            ] {
                if on {
                    style = style.add_modifier(m);
                }
            }
            frame.buffer_mut()[(inner.x + x, inner.y + y)]
                .set_symbol(if text.is_empty() { " " } else { &text })
                .set_style(style);
        }
    }
    if focused && !screen.hide_cursor() {
        let (y, x) = screen.cursor_position();
        if x < inner.width && y < inner.height {
            frame.set_cursor_position((inner.x + x, inner.y + y));
        }
    }
}

fn vt_color(color: vt100::Color) -> Color {
    match color {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

/// The index of the row under a mouse position, given where the rows are drawn and
/// how far the list has scrolled.
pub fn row_at(rows_area: Rect, offset: usize, x: u16, y: u16) -> Option<usize> {
    let inside =
        x >= rows_area.x && x < rows_area.right() && y >= rows_area.y && y < rows_area.bottom();
    inside.then(|| offset + usize::from(y - rows_area.y))
}

fn panel(title: String, color: Color, border: Color) -> Block<'static> {
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(border));
    if title.is_empty() {
        return block;
    }
    block.title(Line::from(Span::styled(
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
    time: (u64, u64),
) -> Rect {
    let sessions = rows.iter().filter(|r| r.session.is_some()).count();
    // the archive is told apart at a glance: another title and another colour
    let (title, accent) = if app.archive {
        ("Archive", YELLOW())
    } else {
        ("Sessions", BLUE())
    };
    let block = panel(title.into(), accent, accent).title_top(
        Line::from(Span::styled(
            format!(" {sessions} "),
            Style::new().fg(MUTED()),
        ))
        .right_aligned(),
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if rows.is_empty() {
        let text = if app.query().is_some() {
            vec![Line::from("No matches").fg(MUTED())]
        } else if app.archive {
            vec![
                Line::from("The archive is empty").fg(MUTED()),
                Line::from(""),
                Line::from("a  on a group moves it here    Shift+A  back").fg(FAINT()),
            ]
        } else if app.listed {
            vec![
                Line::from("No sessions yet").fg(MUTED()),
                Line::from(""),
                Line::from("n  new group    c  new session    i  quick session").fg(FAINT()),
            ]
        } else {
            vec![Line::from("Loading…").fg(MUTED())]
        };
        let [middle] = Layout::vertical([Constraint::Length(text.len() as u16)])
            .flex(Flex::Center)
            .areas(inner);
        frame.render_widget(Paragraph::new(text).alignment(Alignment::Center), middle);
        return inner;
    }

    let width = usize::from(inner.width);
    let flat = app.query().is_some();
    let items = rows.iter().enumerate().map(|(i, row)| {
        let at = At {
            flat,
            selected: i == app.index,
            width,
            time,
        };
        ListItem::new(line(app, row, rows.get(i + 1), at))
    });
    // The cursor row is coloured by `line`, not by the list: the list would paint over
    // the flash of a row that is both selected and waiting.
    frame.render_stateful_widget(List::new(items), inner, list);
    // the row a dragged one would land on: inside it, or a line above it
    if let Some((i, above)) = app.drag.as_ref().and_then(|d| d.to)
        && let Some(y) = i
            .checked_sub(list.offset())
            .filter(|&y| y < usize::from(inner.height))
    {
        // a line between rows is the underline of the row before
        let (y, look) = match (above, y.checked_sub(1)) {
            (true, Some(prev)) => (prev, Style::new().fg(BLUE()).underlined()),
            (true, None) => (y, Style::new().fg(BLUE()).bold()),
            (false, _) => (y, Style::new().add_modifier(Modifier::REVERSED)),
        };
        let row = Rect::new(inner.x, inner.y + y as u16, inner.width, 1);
        frame.buffer_mut().set_style(row, look);
    }
    if rows.len() > usize::from(inner.height) {
        let bar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .track_symbol(None)
            .thumb_symbol("▐")
            .thumb_style(Style::new().fg(FAINT()));
        let mut state = ScrollbarState::new(rows.len()).position(app.index);
        frame.render_stateful_widget(bar, area.inner(Margin::new(0, 1)), &mut state);
    }
    inner
}

/// Icon and colour for a session state.
fn state_look(state: &str) -> (&'static str, Color) {
    match state {
        "working" => ("●", YELLOW()),
        "blocked" => ("◆", MAGENTA()),
        "done" => ("✓", GREEN()),
        "idle" => ("◇", MAGENTA()),
        "failed" => ("✗", RED()),
        "stopped" => ("○", FAINT()),
        _ => ("◌", FAINT()),
    }
}

/// Where a row is drawn and when.
#[derive(Clone, Copy)]
struct At {
    /// Search results: no tree, so the row names its group itself.
    flat: bool,
    selected: bool,
    width: usize,
    /// Unix milliseconds and the animation step they fall in.
    time: (u64, u64),
}

/// The word and Pac-Man walking along the icon, the gap and the word. He walks right
/// and eats the letters ahead of him, then walks back left and the word grows again
/// behind him. Returns the blank cells before him, his shape, and the cells after him.
fn pacman(step: u64) -> (usize, char, String) {
    let cells: Vec<char> = [' ', ' '].into_iter().chain(WORD.chars()).collect();
    let reach = cells.len() - 1;
    let s = (step % (2 * reach as u64)) as usize;
    let (pos, facing_right) = if s < reach {
        (s, true)
    } else {
        (2 * reach - s, false)
    };
    let shape = match (step.is_multiple_of(2), facing_right) {
        (false, _) => PAC_SHUT,
        (true, true) => PAC_RIGHT,
        (true, false) => PAC_LEFT,
    };
    (pos, shape, cells[pos + 1..].iter().collect())
}

/// The icon, the gap and the state label, 14 columns.
fn state_spans(s: &Session, step: u64) -> Vec<Span<'static>> {
    if s.state == "working" {
        let (before, shape, after) = pacman(step / PAC_TICKS);
        let used = before + 1 + after.chars().count();
        return vec![
            Span::raw(" ".repeat(before)),
            Span::styled(shape.to_string(), Style::new().fg(YELLOW()).bold()),
            Span::styled(after, Style::new().fg(YELLOW())),
            Span::raw(" ".repeat(STATE_COLUMNS - used)),
        ];
    }
    let (icon, color) = state_look(&s.state);
    let label_style = match s.state.as_str() {
        "blocked" => Style::new().fg(MAGENTA()).bold(),
        "failed" => Style::new().fg(RED()),
        "done" => Style::new().fg(MUTED()),
        "idle" => Style::new().fg(MAGENTA()),
        _ => Style::new().fg(FAINT()),
    };
    vec![
        Span::styled(icon, Style::new().fg(color)),
        Span::raw(" "),
        Span::styled(format!("{:<11} ", label(&s.state)), label_style),
    ]
}

/// A row that waits for the user blinks in its colour: white when a session needs
/// input, green when it is done, purple when it is idle, red when it failed.
fn flash(kind: Kind, step: u64) -> Option<Color> {
    if !(step / FLASH_TICKS).is_multiple_of(2) {
        return None;
    }
    Some(match kind {
        Kind::Input => WHITE(),
        Kind::Done => GREEN(),
        Kind::Idle => MAGENTA(),
        Kind::Failed => RED(),
    })
}

fn line(app: &App, row: &Row, next: Option<&Row>, at: At) -> Line<'static> {
    let At {
        flat,
        selected,
        width,
        time: (now, step),
    } = at;
    let Some(s) = &row.session else {
        return header(app, row, selected, width);
    };
    let warm = s.warm(now);
    // a bar marks the cursor; a green tick in the gutter marks a warm session
    let gutter = if selected {
        Span::styled("▌", Style::new().fg(BLUE()))
    } else if warm {
        Span::styled("▎", Style::new().fg(GREEN()))
    } else {
        Span::raw(" ")
    };
    let last = next.is_none_or(|r| r.session.is_none());
    let guide = match (flat, last) {
        (true, _) => "    ",
        (_, true) => " ╰─ ",
        _ => " ├─ ",
    };
    let guide = Span::styled(guide, Style::new().fg(FAINT()));
    let name_style = if warm {
        Style::new().fg(FG()).bold()
    } else {
        Style::new().fg(MUTED())
    };
    let tag = if s.interactive { " [interactive]" } else { "" };
    let indent = 2 * row.depth; // the same step as the group headers
    let room = width.saturating_sub(PREFIX + AGE_COLUMN + indent);
    let name = fit(&s.name, room.saturating_sub(tag.len()));
    let used = Line::from(format!("{name}{tag}")).width();
    // tags take whatever the name leaves over, when that is enough to read
    let mut chips: Vec<String> = app.config.tags.get(&s.key).map_or_else(Vec::new, |tags| {
        tags.iter().map(|t| format!("#{t}")).collect()
    });
    if flat {
        chips.insert(0, format!("▸ {}", row.group));
    }
    let left = room.saturating_sub(used);
    let chips = if chips.is_empty() || left < 5 {
        String::new()
    } else {
        fit(&format!("  {}", chips.join(" ")), left)
    };
    let padding = left.saturating_sub(Line::from(chips.as_str()).width());
    let mut spans = vec![gutter, Span::raw(" ".repeat(indent)), guide];
    spans.extend(state_spans(s, step));
    spans.extend([
        Span::styled(name, name_style),
        Span::styled(tag, Style::new().fg(FAINT())),
        Span::styled(chips, Style::new().fg(CYAN())),
        Span::raw(" ".repeat(padding)),
        Span::styled(
            format!(" {:>4} ", age(now, s.active)),
            Style::new().fg(FAINT()),
        ),
    ]);
    if selected {
        for span in &mut spans {
            span.style = span.style.bg(SELECTION());
        }
    }
    if let Some(kind) = app.attention.get(&s.key).map(|a| a.kind)
        && let Some(bg) = flash(kind, step)
    {
        for span in &mut spans {
            span.style = span.style.fg(DARK()).bg(bg).bold();
        }
    }
    Line::from(spans)
}

fn header(app: &App, row: &Row, selected: bool, width: usize) -> Line<'static> {
    let folded = app.config.collapsed.contains(&row.group);
    let color = if row.group == UNGROUPED {
        MUTED()
    } else if row.group == ACTIVE {
        GREEN()
    } else {
        BLUE()
    };
    let total: usize = row.states.iter().map(|(_, n)| n).sum();
    let mut spans = vec![
        if selected {
            Span::styled("▌", Style::new().fg(BLUE()))
        } else {
            Span::raw(" ")
        },
        Span::raw("  ".repeat(row.depth)),
        Span::styled(if folded { " ▸ " } else { " ▾ " }, Style::new().fg(FAINT())),
        Span::styled(row.label.clone(), Style::new().fg(color).bold()),
    ];
    if total == 0 {
        spans.push(Span::styled("  empty", Style::new().fg(FAINT()).italic()));
    }
    for (state, n) in &row.states {
        let (icon, color) = state_look(state);
        spans.push(Span::raw("  "));
        spans.push(Span::styled(icon, Style::new().fg(color)));
        spans.push(Span::styled(format!(" {n}"), Style::new().fg(MUTED())));
    }
    if let Some(note) = app.config.group_notes.get(&row.group) {
        let room = width.saturating_sub(Line::from(spans.clone()).width() + 4);
        if room > 3 {
            spans.push(Span::styled(
                format!("  {}", fit(note, room)),
                Style::new().fg(FAINT()).italic(),
            ));
        }
    }
    if let Some(note) = app.config.group_notes.get(&row.group) {
        let room = width.saturating_sub(Line::from(spans.clone()).width() + 4);
        if room > 3 {
            spans.push(Span::styled(
                format!("  {}", fit(note, room)),
                Style::new().fg(FAINT()).italic(),
            ));
        }
    }
    if selected {
        // the colour has to reach the right edge, so it is painted as spaces
        let used = Line::from(spans.clone()).width();
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
        for span in &mut spans {
            span.style = span.style.bg(SELECTION());
        }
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
    let block = panel(title, MUTED(), BORDER());
    let inner = block.inner(area);
    let size = (usize::from(inner.width), usize::from(inner.height));
    // the text is wrapped here, to know how many messages fit
    let text = row.map_or_else(Text::default, |row| preview_text(app, row, now, size));
    frame.render_widget(Paragraph::new(text).block(block), area);
}

/// `text` as lines of at most `width` columns, broken at spaces where it can be; a
/// word wider than a line is cut. Blank lines in the text stay.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let joined = if line.is_empty() {
                word.to_string()
            } else {
                format!("{line} {word}")
            };
            if Line::from(joined.as_str()).width() <= width {
                line = joined;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            let mut rest = word;
            while Line::from(rest).width() > width {
                let head = head_of(rest, width);
                lines.push(head.to_string());
                rest = &rest[head.len()..];
            }
            line = rest.to_string();
        }
        lines.push(line);
    }
    lines
}

/// The longest start of `text` that is at most `width` columns wide, at least one char.
fn head_of(text: &str, width: usize) -> &str {
    let mut end = 0;
    for (at, c) in text.char_indices() {
        let next = at + c.len_utf8();
        if end > 0 && Line::from(&text[..next]).width() > width {
            break;
        }
        end = next;
    }
    &text[..end]
}

fn field(name: &str, value: Vec<Span<'static>>) -> Line<'static> {
    let mut spans = vec![Span::styled(
        format!(" {name:<6}"),
        Style::new().fg(FAINT()),
    )];
    spans.extend(value);
    Line::from(spans)
}

fn plain(text: String) -> Span<'static> {
    Span::styled(text, Style::new().fg(FG()))
}

fn preview_text(app: &App, row: &Row, now: u64, size: (usize, usize)) -> Text<'static> {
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
            lines.push(Line::from(" empty").fg(FAINT()).italic());
        }
        if let Some(note) = app.config.group_notes.get(&row.group) {
            lines.push(Line::from(""));
            for (i, part) in wrap(note, size.0.saturating_sub(8)).into_iter().enumerate() {
                let label = if i == 0 { "note" } else { "" };
                lines.push(field(
                    label,
                    vec![Span::styled(part, Style::new().fg(YELLOW()))],
                ));
            }
        }
        if let Some(note) = app.config.group_notes.get(&row.group) {
            lines.push(Line::from(""));
            for (i, part) in wrap(note, size.0.saturating_sub(8)).into_iter().enumerate() {
                let label = if i == 0 { "note" } else { "" };
                lines.push(field(
                    label,
                    vec![Span::styled(part, Style::new().fg(YELLOW()))],
                ));
            }
        }
        lines.push(Line::from(""));
        lines.push(Line::from(" Enter  fold").fg(FAINT()));
        if row.group != ACTIVE {
            lines.push(Line::from(" e      describe").fg(FAINT()));
        }
        if !not_a_group(&row.group) {
            lines.push(Line::from(" J K    reorder").fg(FAINT()));
            lines.push(Line::from(" x      delete group").fg(FAINT()));
        }
        return Text::from(lines);
    };
    Text::from(session_lines(app, row, s, now, size))
}

/// Lines a message may take in the preview before it ends in "…".
const MESSAGE_LINES: usize = 4;

/// The latest messages that fit in `room` lines, oldest first, newest always included.
fn message_lines(messages: &[Message], width: usize, room: usize) -> Vec<Line<'static>> {
    let mut blocks: Vec<Vec<Line<'static>>> = Vec::new();
    let mut used = 0;
    for message in messages.iter().rev() {
        let (name, color) = match message.role {
            Role::User => ("you", BLUE()),
            Role::Claude => ("claude", MAGENTA()),
        };
        let mut body = wrap(&message.text, width.saturating_sub(2));
        if body.len() > MESSAGE_LINES {
            body.truncate(MESSAGE_LINES);
            if let Some(last) = body.last_mut() {
                *last = fit(&format!("{last} …"), width.saturating_sub(2));
            }
        }
        let mut block = vec![Line::from(Span::styled(
            format!(" {name}"),
            Style::new().fg(color).bold(),
        ))];
        block.extend(
            body.into_iter()
                .map(|l| Line::from(format!("  {l}")).fg(FG())),
        );
        // a gap between messages, except above the oldest one that is shown
        let needed = block.len() + usize::from(!blocks.is_empty());
        if used + needed > room {
            if blocks.is_empty() {
                block.truncate(room); // the newest message is shown even when it is long
                blocks.push(block);
            }
            break;
        }
        used += needed;
        blocks.push(block);
    }
    let mut lines = Vec::new();
    for (i, block) in blocks.into_iter().rev().enumerate() {
        if i > 0 {
            lines.push(Line::from(""));
        }
        lines.extend(block);
    }
    lines
}

fn session_lines(
    app: &App,
    row: &Row,
    s: &Session,
    now: u64,
    (width, height): (usize, usize),
) -> Vec<Line<'static>> {
    let (icon, color) = state_look(&s.state);
    let warmth = match (s.warm(now), s.active) {
        (true, _) => Span::styled(" · warm, context cached", Style::new().fg(GREEN())),
        (false, 0) => Span::styled(" · cold", Style::new().fg(FAINT())),
        (false, then) => Span::styled(
            format!(" · cold, last active {} ago", age(now, then)),
            Style::new().fg(FAINT()),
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
            vec![Span::styled(row.group.clone(), Style::new().fg(BLUE()))],
        ),
        field("dir", vec![plain(short(&s.cwd))]),
        field(
            "id",
            vec![plain(s.id.clone().unwrap_or_else(|| "interactive".into()))],
        ),
    ];
    if let Some((_, tokens)) = app.context.as_ref().filter(|(key, _)| *key == s.key) {
        // shortcut: the window size is not in the conversation file; 200k unless the
        // context already holds more, then 1M
        let window = if *tokens > 200_000 {
            1_000_000.0
        } else {
            200_000.0
        };
        let used = *tokens as f64 / window * 100.0;
        lines.push(field(
            "ctx",
            vec![
                Span::styled(
                    format!("{used:.0}%"),
                    Style::new().fg(usage_color(used)).bold(),
                ),
                Span::styled(
                    format!("  {}k / {}k", tokens / 1000, window as u64 / 1000),
                    Style::new().fg(FAINT()),
                ),
            ],
        ));
    }
    if let Some(tags) = app.config.tags.get(&s.key) {
        let chips = tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>();
        lines.push(field(
            "tags",
            vec![Span::styled(chips.join(" "), Style::new().fg(CYAN()))],
        ));
    }
    if let Some(note) = app.config.notes.get(&s.key) {
        // the label takes 7 columns; further lines of the note line up under the text
        for (i, part) in wrap(note, width.saturating_sub(8)).into_iter().enumerate() {
            let label = if i == 0 { "note" } else { "" };
            lines.push(field(
                label,
                vec![Span::styled(part, Style::new().fg(YELLOW()))],
            ));
        }
    }
    if app.config.hidden.contains(&s.key) {
        lines.push(field(
            "",
            vec![Span::styled("hidden", Style::new().fg(YELLOW()))],
        ));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(format!(" ── last {PREVIEW_MESSAGES} messages ──")).fg(FAINT()));
    let room = height.saturating_sub(lines.len());
    let messages = match &app.preview {
        Some((key, messages)) if *key == s.key => Some(messages),
        _ => None,
    };
    match messages {
        None => lines.push(Line::from(" loading…").fg(FAINT()).italic()),
        Some(messages) if messages.is_empty() => {
            // nothing readable in the conversation: show what the job says about itself
            let detail: String = s.detail.chars().take(PREVIEW_CHARS).collect();
            let text = if detail.is_empty() {
                "no messages yet".into()
            } else {
                detail
            };
            for part in wrap(&text, width.saturating_sub(2)).into_iter().take(room) {
                lines.push(Line::from(format!(" {part}")).fg(MUTED()));
            }
        }
        Some(messages) => lines.extend(message_lines(messages, width, room)),
    }
    lines
}

fn usage_color(percent: f64) -> Color {
    match percent {
        p if p >= 85.0 => RED(),
        p if p >= 60.0 => YELLOW(),
        _ => BLUE(),
    }
}

/// `5h 12% 2h10m  7d 37%`: the account's plan windows, with the time left on the
/// first one.
fn usage_spans(app: &App, now_secs: u64) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    for (name, reset, used) in &app.usage {
        spans.push(Span::styled(format!("{name} "), Style::new().fg(CYAN())));
        spans.push(Span::styled(
            format!("{used:.0}%"),
            Style::new().fg(usage_color(*used)).bold(),
        ));
        if *name == "5h" {
            let left = reset.saturating_sub(now_secs);
            let time = if left >= 3600 {
                format!(" {}h{:02}m", left / 3600, left % 3600 / 60)
            } else {
                format!(" {}m", left / 60)
            };
            spans.push(Span::styled(time, Style::new().fg(FAINT())));
        }
        spans.push(Span::raw("  "));
    }
    spans
}

fn draw_status(frame: &mut Frame, app: &App, total: usize, area: Rect) {
    let (mode, bg) = if app.help {
        (" HELP ", MAGENTA())
    } else if app.input.is_some() {
        (" INPUT ", GREEN())
    } else if app.archive {
        (" ARCHIVE ", YELLOW())
    } else {
        (" NORMAL ", BLUE())
    };
    let toggle = |name: &'static str, on: bool| {
        if on {
            Span::styled(name, Style::new().fg(GREEN()))
        } else {
            Span::styled(
                name,
                Style::new().fg(FAINT()).add_modifier(Modifier::CROSSED_OUT),
            )
        }
    };
    let mut left = vec![
        Span::styled(mode, Style::new().fg(DARK()).bg(bg).bold()),
        Span::raw("  "),
        toggle("notify", app.config.notify),
        Span::raw("  "),
        toggle("sound", app.config.sound),
        Span::raw("  "),
        toggle("dock", app.config.dock),
        Span::raw("  "),
        toggle("update", app.config.auto_update),
    ];
    if app.update_ready {
        left.push(Span::styled(
            "  ⟳ new version ready: restart",
            Style::new().fg(YELLOW()).bold(),
        ));
    }
    if !app.config.hidden.is_empty() {
        left.push(Span::styled(
            format!("  {} hidden", app.config.hidden.len()),
            Style::new().fg(YELLOW()),
        ));
    }
    let archived = app.config.archived.len() + app.config.archived_sessions.len();
    if !app.archive && archived > 0 {
        left.push(Span::styled(
            format!("  {archived} archived"),
            Style::new().fg(MUTED()),
        ));
    }
    let (text, color) = if app.error.is_empty() {
        (app.message.as_str(), FG())
    } else {
        (app.error.as_str(), RED())
    };
    if !text.is_empty() {
        left.push(Span::styled(format!("  {text}"), Style::new().fg(color)));
    }
    let position = if total == 0 {
        String::new()
    } else {
        format!(" {}/{total} ", app.index + 1)
    };
    let mut right = usage_spans(app, now_ms() / 1000);
    right.extend([
        Span::styled(position, Style::new().fg(FG()).bg(SELECTION())),
        Span::styled(" . settings  ? help ", Style::new().fg(MUTED())),
    ]);
    let right = Line::from(right).right_aligned();
    frame.render_widget(
        Paragraph::new(Line::from(left)).style(Style::new().bg(BAR())),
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
        .style(Style::new().bg(BAR()))
        .title(Line::from(Span::styled(
            format!(" {title} "),
            Style::new().fg(color).bold(),
        )))
}

/// Newest first, stacked down from the top-right corner of `area`.
fn draw_toasts(frame: &mut Frame, app: &App, area: Rect, now: u64) {
    let width = 40.min(area.width.saturating_sub(2));
    if width < 14 {
        return;
    }
    let live = app.toasts.iter().filter(|t| t.until > now);
    for (i, toast) in live.rev().take(TOASTS_SHOWN).enumerate() {
        let y = area.y + 1 + 4 * i as u16;
        if y + 3 > area.bottom() {
            break;
        }
        let rect = Rect::new(area.right() - width - 1, y, width, 3);
        let (title, color) = match toast.kind {
            Kind::Done => ("✓ Done", GREEN()),
            Kind::Idle => ("◇ Idle", MAGENTA()),
            Kind::Input => ("◆ Needs input", WHITE()),
            Kind::Failed => ("✗ Failed", RED()),
        };
        let block = popup_block(title.into(), color);
        let inner = block.inner(rect);
        let name = fit(&toast.name, usize::from(inner.width).saturating_sub(2));
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        frame.render_widget(Line::from(format!(" {name}")).fg(FG()), inner);
    }
}

fn draw_help(frame: &mut Frame, area: Rect) {
    let width = area.width.min(74);
    // key column (15) plus the borders; long descriptions wrap under themselves
    let room = usize::from(width).saturating_sub(19);
    let mut lines: Vec<Line> = Vec::new();
    for (key, what) in KEYS {
        for (i, part) in wrap(what, room).into_iter().enumerate() {
            let key = if i == 0 {
                format!(" {key:<16}")
            } else {
                " ".repeat(17)
            };
            lines.push(Line::from(vec![
                Span::styled(key, Style::new().fg(YELLOW()).bold()),
                Span::styled(part, Style::new().fg(FG())),
            ]));
        }
    }
    let rect = centered(area, width, lines.len() as u16 + 2);
    let block = popup_block("Keys".into(), MAGENTA()).title_bottom(
        Line::from(Span::styled(" any key closes ", Style::new().fg(FAINT()))).right_aligned(),
    );
    frame.render_widget(Clear, rect);
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

fn draw_settings(frame: &mut Frame, app: &App, tab: Tab, area: Rect) {
    let rect = centered(area, 44, 10);
    let tab_label = |t: Tab, text: &'static str| {
        let style = if t == tab {
            Style::new().fg(DARK()).bg(BLUE()).bold()
        } else {
            Style::new().fg(MUTED())
        };
        Span::styled(text, style)
    };
    let mut lines = vec![
        Line::from(vec![
            Span::raw(" "),
            tab_label(Tab::General, " (g)eneral "),
            Span::raw(" "),
            tab_label(Tab::Themes, " (t)hemes "),
        ]),
        Line::from(""),
    ];
    let c = &app.config;
    let items: Vec<(String, bool)> = match tab {
        Tab::General => [
            ("Alerts (toast, flash)", c.notify),
            ("Sound", c.sound),
            ("Sessions in the info pane", c.dock),
            ("Ask before deleting a group", c.confirm_delete),
            ("Auto-update (restart to use)", c.auto_update),
        ]
        .map(|(name, on)| (format!("{name:<29}{}", on_off(on)), on))
        .into(),
        Tab::Themes => THEMES
            .iter()
            .map(|t| {
                (
                    t.0.to_string(),
                    t.0 == c.theme || (c.theme.is_empty() && t.0 == THEMES[0].0),
                )
            })
            .collect(),
    };
    for (i, (text, on)) in items.into_iter().enumerate() {
        let mark = if tab == Tab::Themes && on {
            "● "
        } else {
            "  "
        };
        let style = if i == app.setting {
            Style::new().fg(FG()).bg(SELECTION())
        } else {
            Style::new().fg(FG())
        };
        lines.push(Line::from(Span::styled(
            format!(" {mark}{text:<38}"),
            style,
        )));
    }
    let block = popup_block("Settings".into(), MAGENTA()).title_bottom(
        Line::from(Span::styled(
            " Tab switch · Enter set · Esc close ",
            Style::new().fg(FAINT()),
        ))
        .right_aligned(),
    );
    frame.render_widget(Clear, rect);
    frame.render_widget(Paragraph::new(lines).block(block), rect);
}

/// The task text cut into screen rows of `room` characters; true marks the first
/// line, which names the session. The cursor gets a fresh row when the last is full.
fn task_lines(text: &str, room: usize) -> Vec<(String, bool)> {
    let room = room.max(1);
    // shortcut: counts characters, not display width; wide glyphs may overflow
    let mut lines: Vec<(String, bool)> = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        let mut row: Vec<char> = Vec::new();
        for c in line.chars() {
            if row.len() == room {
                // break after the last space; a word longer than the row is cut
                let at = row.iter().rposition(|c| *c == ' ').map_or(room, |p| p + 1);
                let rest = row.split_off(at);
                lines.push((row.into_iter().collect(), i == 0));
                row = rest;
            }
            row.push(c);
        }
        lines.push((row.into_iter().collect(), i == 0));
    }
    if lines.last().is_some_and(|(l, _)| l.chars().count() == room) {
        lines.push((String::new(), false));
    }
    lines
}

/// Rows the task input takes: its text between two rules, at most half the screen.
fn task_height(text: &str, area: Rect) -> u16 {
    let rows = task_lines(text, usize::from(area.width.saturating_sub(2))).len() as u16;
    (rows + 2).min(area.height / 2).max(3)
}

/// The task for a new session, drawn like Claude Code's own input: full width at the
/// bottom between two rules, `❯` in front, growing upward. The first line is the
/// session's name (bold); Shift+Enter starts a new line.
fn draw_task(frame: &mut Frame, title: &str, text: &str, area: Rect) {
    let rule = Style::new().fg(CYAN());
    let [top, body, bottom] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(area);
    let lines = task_lines(text, usize::from(area.width.saturating_sub(2)));
    // keep the end in view when the task is taller than the room
    let skip = lines.len().saturating_sub(usize::from(body.height));
    let shown: Vec<Line> = lines
        .iter()
        .enumerate()
        .skip(skip)
        .map(|(i, (l, name))| {
            let lead = if i == 0 { "❯ " } else { "  " };
            let style = match name {
                true => Style::new().fg(FG()).bold(),
                false => Style::new().fg(FG()),
            };
            Line::from(vec![
                Span::styled(lead, Style::new().fg(CYAN()).bold()),
                Span::styled(l.clone(), style),
            ])
        })
        .collect();
    let hint = " Enter start · Shift+Enter new line · Esc cancel ";
    let width = usize::from(area.width);
    let head = format!("── {title} ");
    let head_w = Line::from(head.as_str()).width();
    // the hint gives way to a long folder path
    let hint = if head_w + Line::from(hint).width() + 2 <= width {
        hint
    } else {
        ""
    };
    let fill = width.saturating_sub(head_w + Line::from(hint).width());
    frame.render_widget(Clear, area);
    frame.render_widget(
        Line::from(vec![
            Span::styled(head, rule.bold()),
            Span::styled("─".repeat(fill), rule),
            Span::styled(hint, Style::new().fg(FAINT())),
        ]),
        top,
    );
    frame.render_widget(Span::styled("─".repeat(width), rule), bottom);
    if text.is_empty() {
        let placeholder = Line::from(vec![
            Span::styled("❯ ", Style::new().fg(CYAN()).bold()),
            Span::styled("First line names the session", Style::new().fg(FAINT())),
        ]);
        frame.render_widget(placeholder, body);
    } else {
        frame.render_widget(Paragraph::new(shown), body);
    }
    let end = lines.last().map_or(0, |(l, _)| l.chars().count()) as u16;
    let row = (lines.len() - 1 - skip) as u16;
    frame.set_cursor_position((body.x + 2 + end, body.y + row));
}

/// The question before a session is removed or a group with content is deleted.
fn draw_confirm(
    frame: &mut Frame,
    title: &str,
    name: &str,
    detail: &str,
    footer: &str,
    area: Rect,
) {
    let width = area.width.min(64);
    let detail = wrap(detail, usize::from(width).saturating_sub(4));
    let rect = centered(area, width, detail.len() as u16 + 3);
    let block = popup_block(title.into(), RED())
        .title_bottom(Line::from(Span::styled(footer, Style::new().fg(FAINT()))).right_aligned());
    let inner = block.inner(rect);
    let name = fit(name, usize::from(inner.width).saturating_sub(4));
    let mut lines = vec![
        Line::from(format!(
            " {} “{name}”?",
            title.split(' ').next().unwrap_or("")
        ))
        .fg(FG()),
    ];
    lines.extend(
        detail
            .into_iter()
            .map(|d| Line::from(format!(" {d}")).fg(MUTED())),
    );
    frame.render_widget(Clear, rect);
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines), inner);
}

fn is_confirm(prompt: &Prompt) -> bool {
    matches!(
        prompt,
        Prompt::Remove { .. } | Prompt::DeleteGroup { .. } | Prompt::ArchiveGroup { .. }
    )
}

fn draw_prompt(frame: &mut Frame, input: &Input, suggestion: Option<&str>, area: Rect, line: Rect) {
    let (title, completes) = match &input.prompt {
        Prompt::Remove { name, .. } => {
            let detail = "Its conversation is kept; a worktree goes only if safe.";
            let footer = " y confirm · any other key cancels ";
            return draw_confirm(frame, "Remove session", name, detail, footer, area);
        }
        Prompt::DeleteGroup {
            group,
            sessions,
            subgroups,
        } => {
            let detail = if sessions + subgroups == 0 {
                "The group is empty.".to_string()
            } else {
                format!(
                    "{subgroups} subgroups and {sessions} sessions inside; the sessions stay in Ungrouped."
                )
            };
            let footer = " y yes · n no · d don't ask again ";
            return draw_confirm(frame, "Delete group", group, &detail, footer, area);
        }
        Prompt::ArchiveGroup { group } => {
            let detail = "It leaves the main list; Shift+A shows the archive, a restores it.";
            let footer = " y confirm · any other key cancels ";
            return draw_confirm(frame, "Archive group", group, detail, footer, area);
        }
        Prompt::Find { .. } => ("🔍".to_string(), false),
        Prompt::NewGroup => ("New group (a/b nests it)".to_string(), true),
        Prompt::Move { .. } => ("Move to group".to_string(), true),
        Prompt::Rename { .. } => ("Rename session".to_string(), false),
        Prompt::Tags { .. } => ("Tags (comma separated)".to_string(), false),
        Prompt::Describe { .. } => ("Description".to_string(), false),
        Prompt::DescribeGroup { group } => (format!("Description of {group}"), false),
        Prompt::StartDir => ("Directory for the new session".to_string(), true),
        Prompt::Task { dir, group } => {
            let title = match group {
                Some(g) => format!("New session in {g} · {}", short(dir)),
                None => format!("New session · {}", short(dir)),
            };
            return draw_task(frame, &title, &input.text, line);
        }
    };
    let find = matches!(input.prompt, Prompt::Find { .. });
    let hint = if find {
        " ↑ ↓ move · Enter open · Esc back "
    } else if completes {
        " Tab complete · Enter ok · Esc cancel "
    } else {
        " Enter ok · Esc cancel "
    };
    let head = if find {
        format!(" {title} ")
    } else {
        format!(" {title} ❯ ")
    };
    let hint_w = Line::from(hint).width();
    let head_w = Line::from(head.as_str()).width();
    // room for the text and the cursor; the hint gives way on a narrow terminal
    let room = usize::from(line.width).saturating_sub(head_w + 1);
    let show_hint = room > hint_w + 20;
    let room = if show_hint { room - hint_w } else { room };
    // show the end of a line that is too long
    let mut shown = input.text.clone();
    while !shown.is_empty() && Line::from(shown.as_str()).width() > room {
        shown.remove(0);
    }
    let end = (head_w + Line::from(shown.as_str()).width()) as u16;
    // what Tab would write: the missing end of the name, or the whole name when it differs
    let ghost = suggestion.map(|s| match s.strip_prefix(input.text.as_str()) {
        Some(rest) => rest.to_string(),
        None => format!("  ⇥ {s}"),
    });
    let text = Line::from(vec![
        Span::styled(head, Style::new().fg(CYAN()).bold()),
        Span::styled(shown, Style::new().fg(FG())),
        Span::styled(ghost.unwrap_or_default(), Style::new().fg(FAINT())),
    ]);
    frame.render_widget(Clear, line);
    frame.render_widget(text, line);
    if show_hint {
        frame.render_widget(
            Line::from(Span::styled(hint, Style::new().fg(FAINT()))).right_aligned(),
            line,
        );
    }
    frame.set_cursor_position((line.x + end, line.y));
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_docked_session_needs_the_info_pane() {
        assert_eq!(dock_size((80, 30)), None);
        let (cols, rows) = dock_size((120, 31)).unwrap();
        assert_eq!(rows, 28); // status line and the pane's border take three rows
        assert!(cols > 40 && cols < 50);
    }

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
    fn sessions_line_up_under_their_nested_group() {
        let mut app = sample();
        app.config.groups = vec!["Work".into(), "Work/Sub".into()];
        app.config.assign.insert("id0".into(), "Work/Sub".into());
        let out = render(&mut app, 80, 20);
        // the group's arrow and its sessions' guide share a column
        let column = |line: &str, c: &[char]| line.chars().position(|x| c.contains(&x)).unwrap();
        let sub_arrow = out.lines().find(|l| l.contains("Sub")).unwrap();
        let sub_arrow = column(sub_arrow, &['▾']);
        let guide = out
            .lines()
            .find(|l| l.contains("session number 0"))
            .unwrap();
        let guide = column(guide, &['╰', '├']);
        assert_eq!(sub_arrow, guide);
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
        app.config.active = false; // these test the group layout; app.rs tests Active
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

    #[test]
    fn task_wraps_between_words() {
        let rows: Vec<String> = task_lines("fix the login page\nnow", 10)
            .into_iter()
            .map(|(l, _)| l)
            .collect();
        assert_eq!(rows, ["fix the ", "login page", "now"]);
        // a word longer than the row is cut
        assert_eq!(task_lines("abcdefghijkl", 5)[0].0, "abcde");
    }

    #[test]
    fn task_prompt_sits_at_the_bottom_like_claude() {
        let mut app = sample();
        app.key(KeyEvent::from(KeyCode::Char('i')));
        app.paste("Login fix\nmake the magic link work");
        let screen = render(&mut app, 100, 20);
        let rows: Vec<&str> = screen.lines().collect();
        // rule, two text rows, rule, then the status line
        let n = rows.len();
        assert!(rows[n - 5].starts_with("\"── New session"), "{screen}");
        assert!(rows[n - 4].starts_with("\"❯ Login fix"), "{screen}");
        assert!(
            rows[n - 3].starts_with("\"  make the magic link work"),
            "{screen}"
        );
        assert!(rows[n - 2].starts_with("\"────"), "{screen}");
    }

    fn render(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let rows = app.rows();
        let mut list = ListState::default();
        list.select((!rows.is_empty()).then_some(app.index));
        terminal
            .draw(|frame| {
                draw(frame, app, &rows, &mut list);
            })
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
    fn search_shows_the_glass_and_only_matches() {
        let mut app = sample();
        app.input = Some(Input {
            prompt: Prompt::Find { from: None },
            text: "numbr 3".into(),
        });
        let screen = render(&mut app, 220, 24);
        for expected in [
            "🔍",
            "numbr 3",
            "session number 3",
            "▸ Ungrouped",
            "Enter open",
        ] {
            assert!(
                screen.contains(expected),
                "missing {expected:?} in\n{screen}"
            );
        }
        assert!(!screen.contains("session number 1"), "{screen}");
        app.input.as_mut().unwrap().text = "zzz".into();
        assert!(render(&mut app, 140, 24).contains("No matches"));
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
            ". settings  ? help",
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
        let help = render(&mut app, 140, 40);
        assert!(help.contains("any key closes"));
        // the longest description wraps instead of being cut off at the border
        assert!(help.contains("always asks)"), "{help}");
    }

    fn strip(step: u64) -> String {
        let (before, shape, after) = pacman(step);
        format!("{}{shape}{after}", " ".repeat(before))
    }

    #[test]
    fn pacman_eats_the_word_walking_right_and_gives_it_back_walking_left() {
        assert_eq!(strip(0), "C working");
        assert_eq!(strip(1), " Oworking");
        assert_eq!(strip(2), "  Corking");
        assert_eq!(strip(5), "     Oing", "on the k, with ing still ahead");
        assert_eq!(strip(8), "        Ɔ", "everything eaten, turned around");
        assert_eq!(
            strip(9),
            "       Og",
            "turned around, the word returns behind him"
        );
        assert_eq!(strip(10), "      Ɔng");
        assert_eq!(strip(15), " Oworking");
        assert_eq!(strip(16), strip(0), "and round again");
    }

    #[test]
    fn pacman_takes_a_cell_every_other_tick() {
        let s = Session {
            state: "working".into(),
            ..Default::default()
        };
        let text = |step| Line::from(state_spans(&s, step)).to_string();
        assert_eq!(text(0), text(1), "still on the same cell");
        assert_ne!(text(1), text(2), "then he moves on");
        assert_eq!(text(2), text(3));
        assert_eq!(TICK_MS * PAC_TICKS, 180, "a cell every 180 ms");
    }

    #[test]
    fn finds_the_row_under_the_mouse() {
        let area = Rect::new(2, 1, 40, 5);
        assert_eq!(row_at(area, 0, 2, 1), Some(0));
        assert_eq!(row_at(area, 0, 41, 5), Some(4));
        assert_eq!(row_at(area, 3, 10, 3), Some(5), "the list is scrolled");
        assert_eq!(row_at(area, 0, 1, 2), None, "left of the rows");
        assert_eq!(row_at(area, 0, 42, 2), None, "right of the rows");
        assert_eq!(row_at(area, 0, 10, 0), None, "above");
        assert_eq!(row_at(area, 0, 10, 6), None, "below");
    }

    #[test]
    fn a_working_row_never_changes_width_while_pacman_moves() {
        let mut s = Session {
            state: "working".into(),
            ..Default::default()
        };
        let width = |s: &Session, step| {
            let spans = state_spans(s, step);
            Line::from(spans).width()
        };
        for step in 0..40 {
            assert_eq!(width(&s, step), STATE_COLUMNS, "step {step}");
        }
        s.state = "blocked".into();
        assert_eq!(width(&s, 0), STATE_COLUMNS);
    }

    #[test]
    fn rows_that_wait_flash_in_their_colour_and_then_go_back() {
        assert_eq!(flash(Kind::Input, 0), Some(WHITE()));
        assert_eq!(flash(Kind::Done, 4), Some(GREEN()));
        assert_eq!(flash(Kind::Done, 5), None);
        assert_eq!(flash(Kind::Failed, 10), Some(RED()));

        let mut app = sample();
        let waiting = |kind| crate::app::Attention {
            kind,
            until: u64::MAX,
        };
        app.attention.insert("id2".into(), waiting(Kind::Done));
        app.attention.insert("id1".into(), waiting(Kind::Input));
        let rows = app.rows();
        let at = |step| At {
            flat: false,
            selected: false,
            width: 100,
            time: (now_ms(), step),
        };
        let backgrounds = |key: &str, step| {
            let row = rows
                .iter()
                .find(|r| r.session.as_ref().is_some_and(|s| s.key == key));
            let line = line(&app, row.unwrap(), None, at(step));
            line.spans.iter().map(|s| s.style.bg).collect::<Vec<_>>()
        };
        assert!(backgrounds("id2", 0).iter().all(|bg| *bg == Some(GREEN())));
        assert!(backgrounds("id1", 0).iter().all(|bg| *bg == Some(WHITE())));
        assert!(
            backgrounds("id2", 5).iter().all(|bg| bg.is_none()),
            "off phase"
        );
        assert!(
            backgrounds("id0", 0).iter().all(|bg| bg.is_none()),
            "no flag, no flash"
        );
    }

    #[test]
    fn wraps_text_at_spaces_and_cuts_words_that_are_too_long() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("a\n\nb", 10), ["a", "", "b"], "blank lines stay");
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert!(wrap("", 5).is_empty(), "no text, no lines");
        assert_eq!(
            wrap("日本語です", 4),
            ["日本", "語で", "す"],
            "wide characters"
        );
        assert_eq!(wrap("x", 0), ["x"], "never loops on a zero width");
    }

    fn said(role: Role, text: &str) -> Message {
        Message {
            role,
            text: text.into(),
        }
    }

    #[test]
    fn shows_as_many_of_the_latest_messages_as_fit() {
        let messages = [
            said(Role::User, "first"),
            said(Role::Claude, "second"),
            said(Role::User, "third"),
        ];
        let shown = |room| -> Vec<String> {
            message_lines(&messages, 20, room)
                .iter()
                .map(|l| l.to_string())
                .collect()
        };
        // each message is a name line and its text, with a blank line between them
        assert_eq!(
            shown(20),
            [
                " you", "  first", "", " claude", "  second", "", " you", "  third"
            ]
        );
        // too little room drops the oldest first, never the newest
        assert_eq!(shown(5), [" claude", "  second", "", " you", "  third"]);
        assert_eq!(shown(1), [" you"], "the newest is cut, not left out");
        assert!(shown(0).is_empty());
    }

    #[test]
    fn a_long_message_ends_in_an_ellipsis() {
        let long = said(Role::Claude, &"word ".repeat(100));
        let lines = message_lines(&[long], 20, 50);
        assert_eq!(lines.len(), 1 + MESSAGE_LINES);
        assert!(lines.last().unwrap().to_string().ends_with('…'));
    }

    #[test]
    fn the_preview_shows_tags_description_and_the_last_messages() {
        let mut app = sample();
        app.config
            .tags
            .insert("id0".into(), vec!["bug".into(), "urgent".into()]);
        app.config
            .notes
            .insert("id0".into(), "fix the follow alert".into());
        app.preview = Some((
            "id0".into(),
            vec![
                said(Role::User, "please fix the alert"),
                said(Role::Claude, "I changed the sound and it works now"),
            ],
        ));
        app.context = Some(("id0".into(), 50_000));
        app.usage = vec![("5h", u64::MAX / 2, 12.0), ("7d", u64::MAX / 2, 90.0)];
        app.key(KeyEvent::from(KeyCode::Down)); // id0
        let screen = render(&mut app, 140, 24);
        for expected in [
            "25%",
            "50k / 200k",
            "5h 12%",
            "7d 90%",
            "#bug #urgent",
            "fix the follow alert",
            "last 5 messages",
            "you",
            "please fix the alert",
            "claude",
            "I changed the sound and it works now",
        ] {
            assert!(
                screen.contains(expected),
                "missing {expected:?} in\n{screen}"
            );
        }
        // another session's messages are never shown under this one
        app.key(KeyEvent::from(KeyCode::Down));
        let screen = render(&mut app, 140, 24);
        assert!(screen.contains("loading") && !screen.contains("please fix the alert"));
        // nothing readable falls back to the job's own summary
        app.preview = Some(("id1".into(), Vec::new()));
        assert!(render(&mut app, 140, 24).contains("what it was asked to do"));
    }

    #[test]
    fn rows_show_tags_when_the_name_leaves_room() {
        let mut app = sample();
        app.config.tags.insert("id0".into(), vec!["bug".into()]);
        app.config.names.insert("id0".into(), "short".into());
        let screen = render(&mut app, 80, 12);
        assert!(screen.contains("short  #bug"), "{screen}");
    }

    #[test]
    fn every_popup_draws_at_every_size() {
        for (w, h) in [(1, 1), (20, 5), (60, 12), (140, 40)] {
            for prompt in [
                Prompt::Rename { key: "id0".into() },
                Prompt::Tags { key: "id0".into() },
                Prompt::Describe { key: "id0".into() },
                Prompt::Remove {
                    key: "id0".into(),
                    id: "id0".into(),
                    name: "a long session name ".repeat(8),
                },
            ] {
                let mut app = sample();
                app.input = Some(Input {
                    prompt,
                    text: "some text ".repeat(12),
                });
                render(&mut app, w, h);
            }
        }
        let mut app = sample();
        app.input = Some(Input {
            prompt: Prompt::Remove {
                key: "id0".into(),
                id: "id0".into(),
                name: "worker".into(),
            },
            text: String::new(),
        });
        let screen = render(&mut app, 100, 20);
        assert!(screen.contains("Remove “worker”?") && screen.contains("y confirm"));
    }

    /// The background colour of the cell at (x, y) after drawing at time `now`.
    fn background_at(app: &mut App, now: u64, x: u16, y: u16) -> Color {
        let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
        let rows = app.rows();
        let mut list = ListState::default();
        list.select(Some(app.index));
        terminal
            .draw(|frame| {
                draw_at(frame, app, &rows, &mut list, now);
            })
            .unwrap();
        terminal.backend().buffer()[(x, y)].bg
    }

    #[test]
    fn a_done_row_flashes_green_even_under_the_cursor() {
        use crate::app::Attention;
        // a time at which the flash is on
        let on = 1_000_000 * TICK_MS * FLASH_TICKS * 2;
        assert_eq!(flash(Kind::Done, tick(on)), Some(GREEN()));
        let mut app = sample();
        press_down(&mut app, 2); // id1: the cursor is on the row that will flash
        app.attention.insert(
            "id1".into(),
            Attention {
                kind: Kind::Done,
                until: u64::MAX,
            },
        );
        // row 1 is the header, row 2 is id0, row 3 is id1; the list starts at y = 1
        let y = 1 + u16::try_from(app.index).unwrap();
        assert_eq!(
            background_at(&mut app, on, 30, y),
            GREEN(),
            "the selected row"
        );
        // and the same row, flash off, is the selection colour
        let off = on + TICK_MS * FLASH_TICKS;
        assert_eq!(background_at(&mut app, off, 30, y), SELECTION());
    }

    fn press_down(app: &mut App, times: usize) {
        for _ in 0..times {
            app.key(KeyEvent::from(KeyCode::Down));
        }
    }

    #[test]
    fn the_archive_looks_different_from_the_main_list() {
        let mut app = sample();
        app.config.groups = vec!["Old stuff".into()];
        app.config.assign.insert("id0".into(), "Old stuff".into());
        app.config.archived = vec!["Old stuff".into()];

        let main = render(&mut app, 140, 24);
        assert!(main.contains("Sessions") && main.contains("NORMAL"));
        assert!(
            main.contains("1 archived"),
            "the main list says something is archived"
        );
        assert!(!main.contains("Old stuff"), "and does not show it");

        app.archive = true;
        let archive = render(&mut app, 140, 24);
        for expected in ["Archive", "ARCHIVE", "Old stuff"] {
            assert!(
                archive.contains(expected),
                "missing {expected:?} in\n{archive}"
            );
        }
        assert!(!archive.contains("NORMAL") && !archive.contains("archived"));
        assert!(
            !archive.contains("session number 1"),
            "only the archived group"
        );

        app.config.archived.clear();
        let empty = render(&mut app, 100, 14);
        assert!(empty.contains("The archive is empty"), "{empty}");

        // the archive and its empty message draw at any size
        for (w, h) in [(1, 1), (20, 4), (60, 10)] {
            render(&mut app, w, h);
        }
    }

    #[test]
    fn toasts_show_the_name_and_how_it_ended() {
        use crate::app::Toast;
        let mut app = sample();
        for (kind, name) in [(Kind::Done, "alpha"), (Kind::Input, "beta")] {
            app.toasts.push(Toast {
                kind,
                name: name.into(),
                until: u64::MAX,
            });
        }
        let screen = render(&mut app, 140, 24);
        for expected in ["Done", "alpha", "Needs input", "beta"] {
            assert!(
                screen.contains(expected),
                "missing {expected:?} in\n{screen}"
            );
        }
        // too narrow for a toast: skipped instead of panicking
        render(&mut app, 12, 10);
    }
}
