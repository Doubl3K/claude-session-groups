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
| → | Open a session, or unfold a group (it never folds one) |
| Ctrl+F | Search names, tags, groups and descriptions while you type, folded groups included. Small typos are fine (Levenshtein distance: 1 in words of 4 to 6 letters, 2 in longer ones), closest match first. ↑ ↓ move, Enter opens the session, Esc goes back to where you were |
| w | Show or hide the Active section: sessions of the last hour, on top |
| z | Fold all groups but Active, or open them all again |
| Z | Fold all groups but Active; again brings back the folds from before |
| n | New empty group. `a/b` makes b a subgroup of a (missing parents are created). Tab takes the grey suggestion: a name that starts with what you typed, else the closest one by edit distance |
| m | Move the session into a group (new names create the group, Tab completes, `Ungrouped` clears it) |
| J / K | Move the selected group header down / up |
| x | Delete the selected group and the groups inside it (their sessions go back to Ungrouped). Asks first: y yes, n no, d deletes and stops asking (settings turns it back on) |
| a | Archive the selected group (in the archive: restore it) |
| A (Shift+A) | Show the archive, or go back to the main list (Esc also goes back) |
| Ctrl+H (or Backspace) | Hide the session |
| H | Show all hidden sessions again |
| r | Rename the session (shown only here; Claude keeps its own name; empty text undoes it) |
| t | Set tags, e.g. `bug, twitch` (empty text clears them) |
| e | Write a one-line description of the session, or of the group when on a group header (empty text clears it) |
| d | Remove the session: asks first, then runs `claude rm` (its conversation is kept) |
| p | Open sessions inside the info pane (right side, 100+ columns) instead of full screen; a narrower terminal still opens them full screen |
| N / S | Toggle the alerts (toast and blinking row) / the sound |
| c | Start a background session in a directory you pick (Tab completes the path) |
| i | Type a task and start a session in the focused group (in the focused session's directory); with no group focused it goes to Ungrouped |
| U | Toggle the auto-update (see below) |
| ? | Show this key list inside the app |
| q / Ctrl+C | Quit |

Inside an opened session, **←** on an empty prompt (or **Ctrl+Z**) returns to this
dashboard instead of Claude's own agent view. With text in the prompt, ← still moves
the cursor; **Shift+Esc** returns even then (needs a terminal that reports Shift on
Esc). Opening a stopped session starts it again.

With **p** on, Enter or → shows the session live in the info pane and the keys go to it
(the pane border turns blue). ← on an empty prompt or Ctrl+Z gives the keys back to the
list while the session stays in the pane; Enter or → focuses it again. Moving the cursor
to another row closes it. The mouse is not passed on to a docked session.

A green tick in the left gutter means the session is warm: working, or used within the
last five minutes, so Claude's prompt cache still holds its context. States are the
ones of `claude agents`: working ●, needs input ◆, done ✓, failed ✗. On a wide
terminal (100+ columns) the right side previews the selected session: its state,
group, directory, tags and description, and the last five messages of the
conversation (yours and Claude's, without tool calls), as many as fit. Tags also
show in the list when the name leaves room.

The archive is for groups you are not working on right now. `a` on a group (or on any
session in it) moves the whole group out of the main list; `A` switches to the archive,
which looks different (yellow, "Archive", an ARCHIVE pill) and lists only archived
groups. There, `a` brings a group back to where it was. Archived sessions keep their
tags and notes but stay quiet: no toast, blinking or sound. Ungrouped cannot be
archived, and new groups and sessions cannot be started from inside the archive.

Removing runs `claude rm`, which takes the session off the list and deletes its
worktree only when that is safe; it refuses when unpushed work is left, and the
dashboard shows why. It never forces. The conversation stays, and `claude --resume`
still lists it.

The look follows LazyVim: rounded panels, the Tokyo Night colours, a statusline with a
mode pill, and popups for prompts and `?`. It uses 24-bit colour and plain Unicode
symbols, so no Nerd Font is needed.

A working session shows Pac-Man where its icon would be: he walks right and eats the
word "working", then walks back left while the word grows again behind him, one cell
every 180 ms.

The mouse is reported to the dashboard so that hovering can stop a blinking row; the
wheel moves the selection. To select text with the mouse, hold Shift. While a session
is open the mouse belongs to Claude as usual.

When a visible session stops working the dashboard alerts you, inside its own window:

- a toast in the top-right corner with the session name and how it ended, gone after
  five seconds;
- the row blinks for five seconds, or until you hover it with the mouse, move the
  cursor onto it or open it: white when it needs input, green when it is done, red
  when it failed. It shows on the row under the cursor too;
- a sound, one of Windows' built-in system sounds (Exclamation), so every Windows
  machine has it. It plays through `powershell.exe`, so it works on WSL only.

No Windows notification is used, so nothing shows up next to Outlook's. `N` switches
the toast and blinking off, `S` the sound; hidden sessions never alert. The alerts
appear while the dashboard is on screen. A session that finishes while you are inside
another one alerts when you return.

## Config

`~/.config/claude-project-manager/config.json`, written by the app and safe to edit:

```json
{
  "groups": ["Stream", "Errands"],
  "assign": { "96444a10": "Stream" },
  "hidden": [],
  "archived": ["Old stream stuff"],
  "names": { "96444a10": "Chest LED screen" },
  "tags": { "96444a10": ["twitch", "urgent"] },
  "notes": { "96444a10": "Check the follow alert on stream" },
  "collapsed": [],
  "notify": true,
  "sound": true,
  "dock": false,
  "auto_update": true
}
```

`groups` is the display order, archived groups included, so a restored group returns
to its old place. Sessions not in `assign` are listed as Ungrouped.

## Auto-update

On by default; **U**, or Settings (`.`), toggles it (`auto_update` in the config, read again at every check).
Ten seconds after start and then hourly, the app asks GitHub for the newest commit of
the repo's default branch. When it differs from the last one installed, it pulls it
into its own clone (`~/.cache/claude-project-manager/src`, your checkout is never
touched), runs `cargo install --path . --locked --force` and shows
"⟳ new version ready: restart" in the status bar (plus the sound, if on). The running
copy is not replaced; restart it to use the new one. It needs a signed-in `git` for the
private repo (`gh auth setup-git`) and `cargo`. The first run on a device rebuilds once.

## How it works

| Module | Job |
|---|---|
| `data` | Reads sessions in background threads |
| `attach` | Hosts `claude attach` in a pseudo-terminal so ← can be caught |
| `notify` | The alert sound through PowerShell |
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
