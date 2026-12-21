//! The config file and path handling.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::{env, fs, io};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Serialize, Deserialize)]
pub struct Config {
    /// Group paths in display order; "a/b" is the group b inside a. Sessions in none of
    /// them are listed as "Ungrouped".
    #[serde(default)]
    pub groups: Vec<String>,
    /// Session key to group name.
    #[serde(default)]
    pub assign: BTreeMap<String, String>,
    #[serde(default)]
    pub hidden: Vec<String>,
    /// Groups moved out of the main list into the archive. They keep their place in
    /// `groups`, so restoring one puts it back where it was.
    #[serde(default)]
    pub archived: Vec<String>,
    /// Single sessions moved into the archive, whatever group they are in.
    #[serde(default)]
    pub archived_sessions: Vec<String>,
    /// Session key to the name shown here; Claude's own name stays untouched.
    #[serde(default)]
    pub names: BTreeMap<String, String>,
    #[serde(default)]
    pub tags: BTreeMap<String, Vec<String>>,
    /// Session key to a one-line description.
    #[serde(default)]
    pub notes: BTreeMap<String, String>,
    /// Group name to a one-line description.
    #[serde(default)]
    pub group_notes: BTreeMap<String, String>,
    /// Group names that are folded.
    #[serde(default)]
    pub collapsed: Vec<String>,
    #[serde(default = "yes")]
    pub notify: bool,
    #[serde(default = "yes")]
    pub sound: bool,
    /// Open sessions inside the info pane instead of taking over the whole terminal.
    #[serde(default)]
    pub dock: bool,
    /// Ask before `x` deletes a group; "Don't ask again" switches it off.
    #[serde(default = "yes")]
    pub confirm_delete: bool,
    /// Colour theme, by name (see `ui::THEMES`).
    #[serde(default)]
    pub theme: String,
    /// Pull, build and install new versions of the default branch in the background.
    #[serde(default = "yes")]
    pub auto_update: bool,
    /// The folds from before Z folded everything; the next Z puts them back.
    #[serde(default)]
    pub folded_from: Option<Vec<String>>,
    /// Show the Active section: sessions used in the last hour, on top.
    #[serde(default = "yes")]
    pub active: bool,
    /// Keys this version does not know are written back untouched.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

fn yes() -> bool {
    true
}

impl Default for Config {
    fn default() -> Config {
        serde_json::from_str("{}").expect("every field has a default")
    }
}

impl Config {
    /// A missing file is an empty config; a broken one is an error, never overwritten.
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(e) => return Err(e.to_string()),
        };
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        // keep a symlinked config a symlink
        let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        fs::rename(tmp, path)
    }
}

/// Re-reads the file before changing it, so edits made while the app runs are kept.
pub fn update(path: &Path, change: impl FnOnce(&mut Config)) -> Result<Config, String> {
    let mut cfg = Config::load(path)?;
    change(&mut cfg);
    cfg.save(path).map_err(|e| e.to_string())?;
    Ok(cfg)
}

/// Adds `value` to the list or removes it.
pub fn set(list: &mut Vec<String>, value: &str, on: bool) {
    list.retain(|v| v != value);
    if on {
        list.push(value.into());
    }
}

pub fn home() -> String {
    env::var("HOME").unwrap_or_else(|_| "/".into())
}

pub fn config_path() -> PathBuf {
    env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(&home()).join(".config"))
        .join("claude-project-manager/config.json")
}

fn expand(text: &str) -> String {
    match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{}{rest}", home()),
        _ => text.into(),
    }
}

/// Absolute path with `~`, `.`, `..` and trailing slashes resolved; symlinks are kept.
pub fn norm(text: &str) -> String {
    let path = env::current_dir()
        .unwrap_or_else(|_| "/".into())
        .join(expand(text)); // joining an absolute path replaces the base
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out.to_string_lossy().into_owned()
}

pub fn short(path: &str) -> String {
    match path.strip_prefix(&home()) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => path.into(),
    }
}

/// Tab completion for directories: extends `text` as far as all matches agree.
pub fn complete_dir(text: &str) -> String {
    if text == "~" {
        return "~/".into();
    }
    let (head, prefix) = text.split_at(text.rfind('/').map_or(0, |i| i + 1));
    let parent = if head.is_empty() {
        ".".into()
    } else {
        expand(head)
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return text.into();
    };
    let names: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with(prefix) && (prefix.starts_with('.') || !n.starts_with('.')))
        .collect();
    let Some(first) = names.first() else {
        return text.into();
    };
    let common = names.iter().fold(first.clone(), |common, name| {
        common
            .chars()
            .zip(name.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a)
            .collect()
    });
    let slash = if names.len() == 1 { "/" } else { "" };
    format!("{head}{common}{slash}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("cp-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn round_trip_keeps_unknown_keys() {
        let dir = temp("config");
        let path = dir.join("sub/config.json");
        let fresh = Config::load(&path).unwrap();
        assert!(fresh.groups.is_empty() && fresh.notify && fresh.sound);
        update(&path, |c| set(&mut c.collapsed, "/x", true)).unwrap();
        fs::write(
            &path,
            r#"{"groups":["a"],"notify":false,"projects":["/old"],"mine":1}"#,
        )
        .unwrap();
        let cfg = update(&path, |c| set(&mut c.collapsed, "Work", true)).unwrap();
        assert_eq!(cfg.groups, ["a"]);
        assert!(!cfg.notify && cfg.sound);
        let again = Config::load(&path).unwrap();
        assert_eq!(again.other["mine"], 1);
        assert_eq!(again.other["projects"][0], "/old");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn broken_file_is_not_overwritten() {
        let dir = temp("broken");
        let path = dir.join("config.json");
        for bad in ["{broken", "[1]", r#"{"groups":"/x"}"#] {
            fs::write(&path, bad).unwrap();
            assert!(update(&path, |_| {}).is_err(), "{bad}");
            assert_eq!(fs::read_to_string(&path).unwrap(), bad);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn paths() {
        assert_eq!(norm("/a/b/../c/./"), "/a/c");
        assert_eq!(short(&format!("{}/x", home())), "~/x");
        assert_eq!(short(&format!("{}x", home())), format!("{}x", home()));
    }

    #[test]
    fn completes_directories() {
        let dir = temp("complete");
        for name in ["alpha", "alps", ".alhidden"] {
            fs::create_dir(dir.join(name)).unwrap();
        }
        let d = dir.display();
        assert_eq!(complete_dir(&format!("{d}/a")), format!("{d}/alp"));
        assert_eq!(complete_dir(&format!("{d}/alph")), format!("{d}/alpha/"));
        assert_eq!(complete_dir(&format!("{d}/zz")), format!("{d}/zz"));
        fs::remove_dir_all(dir).unwrap();
    }
}
