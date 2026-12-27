<h1 align="center">🧹 swarmjanitor</h1>

<p align="center">
  <b>Keeps a Mac fast and its disk free while many coding agents work.</b>
</p>

<p align="center"><img alt="The menu bar window, filled with made-up data: your Mac is cool, Run now would delete 15 things and free 4.2 GB, then counts, space saved and the folders it can clear, is waiting on or never clears" src="docs/images/menu-bar-window.png" width="320"></p>

<p align="center">
  <a href="LICENSE"><img alt="MIT licence" src="https://img.shields.io/badge/license-MIT-2f6f4e?logo=opensourceinitiative&logoColor=white"></a>
  <a href="https://github.com/outcome-factory/swarmjanitor/tree/badges"><img alt="clones of this repository, last seven days and all time" src="https://img.shields.io/badge/dynamic/json?url=https://raw.githubusercontent.com/outcome-factory/swarmjanitor/badges/clones.json&query=$.badge&label=clones&logo=github&logoColor=white"></a>
</p>

Swarm Janitor runs in the background on a Mac where Claude Code and other coding agents run many sessions at once. It clears what finished sessions leave behind, ends programs nobody uses, and slows busy work while the Mac is hot. It runs on macOS only.

## What it clears

| Leftover | When it goes |
|---|---|
| Scratch folders, git worktrees and plain copies of a repository from a finished session | The session is over and nothing uses the folder. With no known session, it has not changed since the last restart and for 7 days (1 day while free disk is under 20 percent). |
| Folders of a finished run or closed ticket, if you use a task board that starts agents | The run is done, failed or cancelled, or the ticket is closed, and nothing uses the folder. You name the board's records file once in the settings. |
| Old entries in the temp folders, and old run folders in folders you list | Unchanged for 7 days (14 for the run folders you list) and nothing uses them. |
| Caches and build folders that can be made again: developer caches, `node_modules`, Swift `.build` folders | Only while free disk is under 20 percent. An idle `node_modules` goes after 7 days. |
| Programs a gone session left: its process trees, headless browsers, test runs and tool servers | 2 to 5 minutes after the session or program that started them is gone. |
| Idle dev servers, idle device simulators and headless agent jobs with no output | After 60, 30 and 30 minutes without use. |
| One command of an agent that holds over 40 percent of the memory | Memory has been critical for 20 seconds and the command holds no unsaved work. |
| Busy work while the Mac is hot | Lowered or paused, never ended, and resumed once the Mac is cool. |
| Busy Apple background services, such as photo analysis and Siri | Paused when CPU stays over 65 percent for 30 seconds, and back after 5 calm minutes. |

Run `swarmjanitor preview` to list what a run would do now. It does nothing.

## What it never touches

| Never | How it knows |
|---|---|
| Work of a live session | It asks the session records of the Claude desktop app, Claude's headless session files and your board's records whether the owner is alive. A paused session keeps its things. A record that vanished or cannot be read keeps everything. |
| Anything in use | A process inside the folder, a file open inside it, a process that names it, or a lock. |
| Unsaved work | In a git folder: changes not committed, commits that no remote holds, or no remote at all. In a plain copy: files that match no pushed commit. It reads this with plain git, and again just before it deletes. |
| Your own files | No rule reaches Downloads, the Trash, browser profiles, app data or Claude's session history, and no setting changes that. |
| Your apps and open sessions | They are never ended or paused. |
| Anything it cannot check | A check that fails or cannot run keeps the item. |

Every hour it plants a folder with unsaved work, a folder in use and a process with a live owner, and checks that all three survive. If one is lost, it stops all removals until you run `swarmjanitor resume`.

Ask it about one item: `swarmjanitor explain ~/Downloads` prints `verdict: never` and `why: no rule reaches Downloads`.

## Install and first run

Needs macOS, Node 22 or later, and `swift` to build the kernel reader.

```text
git clone https://github.com/outcome-factory/swarmjanitor.git ~/.local/lib/swarmjanitor
mkdir -p ~/.local/bin
ln -s ../lib/swarmjanitor/bin/swarmjanitor.mjs ~/.local/bin/swarmjanitor
swarmjanitor setup
swarmjanitor preview
```

| Step | What it changes on the Mac |
|---|---|
| Clone | Adds one folder. |
| Link | Adds the command. The folder `~/.local/bin` must be on your `PATH`. |
| Setup | Builds the kernel reader, writes and loads two launchd jobs (the engine, and an update check every 5 minutes), adds a session-end hook to Claude's settings, and turns auto-update on. A second run changes nothing. |
| Preview | Nothing. It lists what the first run would do. |

The window in the picture belongs to the Mac app. No packaged app is released yet; the commands guide shows how to build it.

To turn it off and remove it, run these in order:

```text
launchctl bootout gui/$(id -u)/io.github.swarmjanitor.update
launchctl bootout gui/$(id -u)/io.github.swarmjanitor.engine
rm ~/Library/LaunchAgents/io.github.swarmjanitor.update.plist ~/Library/LaunchAgents/io.github.swarmjanitor.engine.plist
rm -rf ~/.local/lib/swarmjanitor ~/.local/bin/swarmjanitor
```

The first two lines stop both jobs, the third deletes their files and the fourth deletes the program. Then delete the session-end hook that names `swarmjanitor.mjs` from Claude's settings, and the folder `~/.swarmjanitor` if you want the logs gone. [The commands guide](docs/commands.md#turn-it-off-and-remove-it) has the details.

## Settings

All of them sit in `~/.swarmjanitor` and take effect when you save the file.

| To | Do this |
|---|---|
| Switch one rule off | In `rules.json`, write `{ "dev-caches": { "on": false } }`. |
| Protect an app | In `rules.json`, write `{ "protected": ["Notes Plus"] }`. |
| Let it tell a finished task-board run from a live one | In `settings.json`, list your board's records file and run folder under `boards`. |
| Turn auto-update off | In `settings.json`, set `"autoUpdate": false`. |
| Send anonymous counts | Run `swarmjanitor metrics on`. They are off until you do. |

## Security and limits

No account, key or password. It never asks for a password and never writes a `sudo` rule. The update job asks GitHub for a new release every 5 minutes; turn auto-update off to stop that.

- ❌ sends counts or error classes unless you turn metrics on
- ❌ reaches the Trash, Downloads, browser profiles or app data
- ❌ ends your own apps

## Guides

- [How the engine works](docs/engine.md): its loops, logs and self-test.
- [Rules, owners and the judge](docs/rules.md): how an item becomes a verdict.
- [Commands, settings and removal](docs/commands.md): every command and file.
- [The window and the API](docs/dashboard-api.md): the Scorecard and the dashboard contract.
- [Metrics](docs/telemetry.md): every field that is counted.
