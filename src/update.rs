//! The auto-updater: checks the GitHub repo for a newer default branch, then pulls,
//! builds and installs it with `cargo install`. It never replaces the running
//! process; the dashboard only tells the user to restart.
//!
//! The build happens in its own clone under the cache directory, so the user's own
//! checkout is never touched. It runs on a background thread, never the UI thread.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::time::Duration;
use std::{env, fs, thread};

use crate::config::{Config, home};
use crate::data::Msg;

const REPO: &str = "https://github.com/Doubl3K/claude-session-groups.git";
const FIRST_CHECK: Duration = Duration::from_secs(10);
const EVERY: Duration = Duration::from_secs(3600);

fn cache_dir() -> PathBuf {
    env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(&home()).join(".cache"))
        .join("claude-project-manager")
}

/// Checks now and then while `auto_update` is on in the config (re-read each time, so
/// the toggle applies at once). Reports one `Msg::Updated` per outcome and stops after
/// a successful install: the next check would only rebuild the same version.
pub fn watch(config: PathBuf, tx: Sender<Msg>) {
    thread::spawn(move || {
        thread::sleep(FIRST_CHECK);
        loop {
            if Config::load(&config).is_ok_and(|c| c.auto_update) {
                match check(REPO, &cache_dir()) {
                    Ok(Some(version)) => {
                        let _ = tx.send(Msg::Updated(Ok(version)));
                        return;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        if tx.send(Msg::Updated(Err(e))).is_err() {
                            return;
                        }
                    }
                }
            }
            thread::sleep(EVERY);
        }
    });
}

/// `Some(short commit)` after installing a newer version, `None` when up to date.
fn check(repo: &str, work: &Path) -> Result<Option<String>, String> {
    let remote = run(Command::new("git").args(["ls-remote", repo, "HEAD"]))?;
    let remote = remote.split_whitespace().next().ok_or("repo has no HEAD")?;
    let marker = work.join("installed");
    if fs::read_to_string(&marker).is_ok_and(|m| m.trim() == remote) {
        return Ok(None);
    }
    let src = work.join("src");
    if src.join(".git").exists() {
        let git = |args: &[&str]| run(Command::new("git").current_dir(&src).args(args));
        git(&["fetch", "--depth", "1", "origin", "HEAD"])?;
        git(&["reset", "--hard", "FETCH_HEAD"])?;
    } else {
        fs::create_dir_all(work).map_err(|e| e.to_string())?;
        run(Command::new("git")
            .args(["clone", "--depth", "1", repo])
            .arg(&src))?;
    }
    run(Command::new("cargo")
        .current_dir(&src)
        .args(["install", "--path", ".", "--locked", "--force"]))?;
    fs::write(&marker, remote).map_err(|e| e.to_string())?;
    Ok(Some(remote.chars().take(7).collect()))
}

/// Runs a command that must not ask anything; on failure the last line it printed.
fn run(command: &mut Command) -> Result<String, String> {
    let out = command
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    Err(err
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("failed")
        .trim()
        .into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds and installs for real: run with `CARGO_INSTALL_ROOT=<temp dir>` so the
    /// installed binary is not replaced: `cargo test update -- --ignored`.
    #[test]
    #[ignore = "builds the crate"]
    fn installs_once_then_is_up_to_date() {
        let dir = env::temp_dir().join(format!("cp-update-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let repo = dir.join("repo.git");
        let here = env!("CARGO_MANIFEST_DIR");
        run(Command::new("git")
            .args(["clone", "--bare", here])
            .arg(&repo))
        .unwrap();
        let repo = repo.to_str().unwrap();
        assert!(check(repo, &dir.join("work")).unwrap().is_some());
        assert_eq!(check(repo, &dir.join("work")).unwrap(), None);
    }
}
