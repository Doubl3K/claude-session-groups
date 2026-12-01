//! Opens a session by running `claude attach` inside a pseudo-terminal we host.
//!
//! Claude binds ← on an empty prompt to its own agent view, which is the screen this
//! dashboard replaces. Hosting the session lets us see that key first: when the
//! prompt is empty we send Ctrl+Z instead, which Claude treats as a clean detach.
//! Everything else passes through untouched.

use std::io::{self, Read, Write, stdout};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use ratatui::crossterm::terminal;

const CTRL_Z: u8 = 0x1a;
const POLL: Duration = Duration::from_millis(100);
/// Claude's last act is leaving its alternate screen. That would show the terminal
/// behind the dashboard until the dashboard is drawn again, so the host drops it:
/// the dashboard never leaves its own alternate screen.
// shortcut: a sequence split across two reads slips through and flashes once; Claude
// writes its exit in one go, so buffer the tail if that ever shows up
const LEAVE_ALT_SCREEN: &[u8] = b"\x1b[?1049l";
/// Undo what a session that was cut short may have left on the terminal.
const RESET: &[u8] = b"\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1004l\x1b[?25h";

fn io_err(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

/// Runs `claude attach <id>` until it ends. Returns a message for the status line,
/// empty when all went well.
pub fn run(id: &str) -> io::Result<String> {
    host("claude", &["attach", id])
}

fn host(program: &str, args: &[&str]) -> io::Result<String> {
    let (cols, rows) = terminal::size().unwrap_or((80, 24));
    let pair = native_pty_system()
        .openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(io_err)?;
    let mut command = CommandBuilder::new(program);
    command.args(args);
    let mut child = pair.slave.spawn_command(command).map_err(io_err)?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(io_err)?;
    let mut writer = pair.master.take_writer().map_err(io_err)?;

    let screen = Arc::new(Mutex::new(vt100::Parser::new(rows, cols, 0)));
    // `finished`: the session has said goodbye or closed the terminal.
    // `left`: it said goodbye (printed its exit sequence); `released`: we gave the
    // terminal back, so whatever it still prints is thrown away.
    let finished = Arc::new(AtomicBool::new(false));
    let left = Arc::new(AtomicBool::new(false));
    let released = Arc::new(AtomicBool::new(false));
    let (wake, mut wake_tx) = UnixStream::pair()?;
    let output = {
        let (screen, finished, left, released) = (
            screen.clone(),
            finished.clone(),
            left.clone(),
            released.clone(),
        );
        thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut out = stdout();
            // any read error means the child closed the terminal
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                if released.load(Ordering::Relaxed) {
                    continue; // keep draining so the child never blocks on a full pipe
                }
                screen.lock().unwrap().process(&buf[..n]);
                let shown = without(&buf[..n], LEAVE_ALT_SCREEN);
                if out.write_all(&shown).and_then(|()| out.flush()).is_err() {
                    break;
                }
                if shown.len() != n {
                    // It has drawn its goodbye. Claude then takes ~0.5s to really
                    // exit, which the dashboard must not wait for.
                    left.store(true, Ordering::Relaxed);
                    finished.store(true, Ordering::Relaxed);
                    let _ = wake_tx.write_all(&[1]);
                }
            }
            finished.store(true, Ordering::Relaxed);
            let _ = wake_tx.write_all(&[1]);
        })
    };

    let mut size = (cols, rows);
    let mut input = [0u8; 4096];
    let mut stdin_open = true;
    while !finished.load(Ordering::Relaxed) {
        if let Ok(now) = terminal::size()
            && now != size
        {
            size = now;
            let _ = pair.master.resize(PtySize {
                rows: now.1,
                cols: now.0,
                pixel_width: 0,
                pixel_height: 0,
            });
            screen.lock().unwrap().set_size(now.1, now.0);
        }
        if !wait_for_input(&wake, stdin_open, POLL) || finished.load(Ordering::Relaxed) {
            continue;
        }
        let n = read_stdin(&mut input);
        if n == 0 {
            stdin_open = false;
            continue;
        }
        let chunk = &input[..n];
        let detach = is_left(chunk) && prompt_is_empty(&screen.lock().unwrap());
        let sent = if detach {
            writer.write_all(&[CTRL_Z])
        } else {
            writer.write_all(chunk)
        };
        if sent.is_err() {
            break;
        }
    }

    let mut out = stdout();
    if left.load(Ordering::Relaxed) {
        released.store(true, Ordering::Relaxed);
        let _ = out.write_all(RESET).and_then(|()| out.flush());
        // the terminal's master side must outlive the child's own shutdown
        let master = pair.master;
        thread::spawn(move || {
            let _ = child.wait();
            drop(master);
        });
        return Ok(String::new());
    }

    // The terminal closed without a goodbye: judge by how the child ended.
    let status = child.wait().map_err(io_err)?;
    let _ = output.join();
    let _ = out.write_all(RESET).and_then(|()| out.flush());
    if status.success() {
        return Ok(String::new());
    }
    let parser = screen.lock().unwrap();
    let last = last_line(parser.screen());
    Ok(format!("attach failed: {last}"))
}

/// `bytes` without any copy of `pattern`.
fn without(bytes: &[u8], pattern: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some(at) = rest.windows(pattern.len()).position(|w| w == pattern) {
        out.extend_from_slice(&rest[..at]);
        rest = &rest[at + pattern.len()..];
    }
    out.extend_from_slice(rest);
    out
}

/// A lone ← key press, as the terminal sends it.
fn is_left(bytes: &[u8]) -> bool {
    matches!(bytes, b"\x1b[D" | b"\x1bOD" | b"\x1b[1;1D")
}

/// True when the input box has nothing typed, which is when Claude would take ← as
/// "go to agent view". The input row is the last one that starts with the prompt mark;
/// the footer hint "← …" is only shown with an empty prompt too.
fn prompt_is_empty(parser: &vt100::Parser) -> bool {
    let screen = parser.screen();
    let (rows, cols) = screen.size();
    let lines: Vec<String> = screen.rows(0, cols).collect();
    let input_row = lines.iter().rev().find(|l| l.trim_start().starts_with('❯'));
    if let Some(row) = input_row {
        return row.trim() == "❯";
    }
    let footer_from = usize::from(rows).saturating_sub(3);
    lines[footer_from..].iter().any(|l| l.contains("← "))
}

fn last_line(screen: &vt100::Screen) -> String {
    let (_, cols) = screen.size();
    let lines: Vec<String> = screen.rows(0, cols).map(|l| l.trim().to_string()).collect();
    lines
        .into_iter()
        .rfind(|l| !l.is_empty())
        .unwrap_or_else(|| "the session ended".into())
}

/// Waits up to `timeout` for a key (when `stdin` is still open) or for the output
/// thread's wake-up. True means a key is ready; it is not consumed.
fn wait_for_input(wake: &UnixStream, stdin: bool, timeout: Duration) -> bool {
    let mut fds = [
        libc::pollfd {
            fd: if stdin { 0 } else { -1 }, // a negative fd is ignored
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: wake.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    // SAFETY: two valid pollfds that live for the whole call.
    unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout.as_millis() as i32) };
    fds[0].revents != 0
}

/// Reads raw bytes from the terminal. Bypasses `std::io::stdin`, whose buffer could
/// hold keys that `poll` can no longer see.
fn read_stdin(buf: &mut [u8]) -> usize {
    // SAFETY: `buf` is valid for `buf.len()` bytes.
    let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
    usize::try_from(n).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(text: &str) -> vt100::Parser {
        let mut parser = vt100::Parser::new(10, 60, 0);
        parser.process(text.replace('\n', "\r\n").as_bytes());
        parser
    }

    #[test]
    fn drops_only_the_alternate_screen_exit() {
        let exit = b"\x1b[?2004l\x1b[?1049l\x1b[>4m";
        assert_eq!(without(exit, LEAVE_ALT_SCREEN), b"\x1b[?2004l\x1b[>4m");
        assert_eq!(without(b"\x1b[?1049h", LEAVE_ALT_SCREEN), b"\x1b[?1049h");
        assert_eq!(without(b"", LEAVE_ALT_SCREEN), b"");
        let twice = b"a\x1b[?1049lb\x1b[?1049lc";
        assert_eq!(without(twice, LEAVE_ALT_SCREEN), b"abc");
    }

    #[test]
    fn only_a_plain_left_arrow_counts() {
        assert!(is_left(b"\x1b[D") && is_left(b"\x1bOD"));
        assert!(!is_left(b"\x1b[C") && !is_left(b"\x1b[1;2D") && !is_left(b"d"));
        assert!(
            !is_left(b"\x1b[D\x1b[D"),
            "a pasted run is not one key press"
        );
    }

    #[test]
    fn detects_an_empty_prompt() {
        let empty = "❯ old message\n  reply\n──────\n❯\u{a0}\n──────\n  auto mode · ← for agents";
        assert!(prompt_is_empty(&screen(empty)));
        let typed = "❯ old message\n──────\n❯ abc\n──────\n  auto mode";
        assert!(!prompt_is_empty(&screen(typed)));
        let menu = "Allow this?\n❯ 1. Yes\n  2. No";
        assert!(!prompt_is_empty(&screen(menu)));
        // the screen has 10 rows, so the footer sits on rows 8 to 10
        let no_mark = "something\n\n\n\n\n\n\n──────\n\n  auto mode · ← for agents";
        assert!(
            prompt_is_empty(&screen(no_mark)),
            "falls back to the footer hint"
        );
        assert!(!prompt_is_empty(&screen("something\n  auto mode")));
    }

    #[test]
    fn reports_the_last_line_of_a_failed_session() {
        let parser = screen("Waking…\nCouldn't wake x — not trusted\n\n");
        assert_eq!(last_line(parser.screen()), "Couldn't wake x — not trusted");
    }

    #[test]
    fn returns_when_the_session_says_goodbye_not_when_it_exits() {
        let start = std::time::Instant::now();
        let message = host("sh", &["-c", r"printf '\033[?1049l'; sleep 3"]).unwrap();
        assert_eq!(message, "");
        assert!(
            start.elapsed() < Duration::from_millis(1500),
            "waited for the exit"
        );
    }

    #[test]
    fn hosts_a_program_and_reports_failure() {
        // stdin is not a terminal under `cargo test`; the host must still finish
        assert_eq!(host("sh", &["-c", "exit 0"]).unwrap(), "");
        let message = host("sh", &["-c", "echo boom; exit 3"]).unwrap();
        assert_eq!(message, "attach failed: boom");
    }
}
