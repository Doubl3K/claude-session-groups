# Claude Project Manager

A fast terminal dashboard for your Claude Code sessions. You decide the groups,
not the directory a session happens to run in.
Written in Rust; it needs the `claude` CLI at run time. Tested on WSL only.

The repo is private, so sign in first on a new device (`gh auth login`).

```bash
gh repo clone Doubl3K/claude-session-groups
cd claude-session-groups
cargo install --path .
claude-project-manager
```

The config (`~/.config/claude-project-manager/config.json`) is per device: copy it
over to bring your groups along. Session ids differ between devices, so groups
only match sessions that exist on both.

## Keys

| Key | Action |
|---|---|
| ↑ ↓ / j k | Move |
| Enter / Space | Fold or unfold a group, or open a session |
| n | New empty group (just a name, no directory) |
| m | Move the session into a group (new names create the group, Tab completes, `Ungrouped` clears it) |
| J / K | Move the selected group header down / up |
| x | Delete the selected group; its sessions go back to Ungrouped |
| Ctrl+H (or Backspace) | Hide the session |
| H | Show all hidden sessions again |
| N / S | Toggle desktop notifications / sound |
| c | Start a background session in a directory you pick (Tab completes the path) |
| ? | Show this key list inside the app |
| q / Ctrl+C | Quit |

Inside an opened session, **←** on an empty prompt (or **Ctrl+Z**) returns to this
dashboard instead of Claude's own agent view. With text in the prompt, ← still moves
the cursor. Opening a stopped session starts it again.

A green tick in the left gutter means the session is warm: working, or used within the
last five minutes, so Claude's prompt cache still holds its context. States are the
ones of `claude agents`: working ●, needs input ◆, done ✓, failed ✗. On a wide
terminal (100+ columns) the right side previews the selected session.

The look follows LazyVim: rounded panels, the Tokyo Night colours, a statusline with a
mode pill, and popups for prompts and `?`. It uses 24-bit colour and plain Unicode
symbols, so no Nerd Font is needed.

When a visible session stops working (done, needs input or failed) you get a toast
and a sound. Both are off-switchable and are skipped for hidden sessions. They go
through `powershell.exe`, so they work on WSL only.

## Config

`~/.config/claude-project-manager/config.json`, written by the app and safe to edit:

```json
{
  "groups": ["Stream", "Errands"],
  "assign": { "96444a10": "Stream" },
  "hidden": [],
  "collapsed": [],
  "notify": true,
  "sound": true
}
```

`groups` is the display order. Sessions not in `assign` are listed as Ungrouped.

## How it works

| Module | Job |
|---|---|
| `data` | Reads sessions in background threads |
| `attach` | Hosts `claude attach` in a pseudo-terminal so ← can be caught |
| `notify` | Toast and sound through PowerShell |
| `app` | State and key handling, without terminal or processes |
| `ui` | Drawing |
| `main` | Event loop and terminal hand-off |

The UI thread never waits on a process or on session data. Updates come from
`~/.claude/jobs/*/state.json`, checked twice a second. That format is not a
documented interface, so `claude agents --json`, run every 5 seconds, covers
interactive sessions and anything the files do not provide.

## Develop

```bash
cargo test
cargo clippy --all-targets
```
