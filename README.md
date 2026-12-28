<h1 align="center">🧹 swarmjanitor</h1>

<p align="center">
  <b>Keeps a Mac fast and its disk free while many coding agents work.</b>
</p>

<p align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="assets/readme/window-dark.png"><img alt="The Swarm Janitor menu bar window, shown with made-up data: what Run now would delete, counts of agents and items, the space saved, and why each item is kept or cleared" src="assets/readme/window-light.png" width="320"></picture></p>

<p align="center">
  <a href="LICENSE"><img alt="MIT licence" src="https://img.shields.io/badge/license-MIT-2f6f4e?logo=opensourceinitiative&logoColor=white"></a>
  <a href="https://github.com/outcome-factory/swarmjanitor/tree/badges"><img alt="clones of this repository, last seven days and all time" src="https://img.shields.io/badge/dynamic/json?url=https://raw.githubusercontent.com/outcome-factory/swarmjanitor/badges/clones.json&query=$.badge&label=clones&logo=github&logoColor=white"></a>
</p>

Swarm Janitor runs in the background on a Mac where Claude Code and other coding agents run many sessions at once. It clears what finished sessions leave behind, ends programs nobody uses, and slows busy work while the Mac is hot.

## Features

- 🛡️ **Live work stays.** A folder a running session owns, or that anything has open, is never touched, and a paused session keeps its things.
- 📝 **Unsaved work stays.** A git folder with changes not committed, commits no remote holds, or no remote at all is kept, and checked again just before any deletion.
- 🧭 **Your files stay.** No rule reaches Downloads, the Trash, browser profiles or app data, and no setting changes that.
- 🔍 **Doubt keeps it.** A check that fails or cannot run keeps the item, and a test every hour proves a planted live folder survives.
- 🧹 **Finished sessions leave no clutter.** Scratch folders, git worktrees and plain copies go once the session is over and nothing uses them. [What goes, and when](docs/rules.md#what-it-clears-in-short).
- 💾 **Disk stays free.** Caches and build folders that can be made again go while free disk is under 20 percent.
- 🧯 **Strays end.** Programs a gone session left end after 2 to 5 minutes, and idle dev servers and simulators after 30 to 60.
- 🌡️ **A hot Mac slows, not stops.** Busy work is lowered or paused, never ended, and resumed once the Mac is cool.
- 🔒 **Private stays private.** No account, key or password, and counts leave the Mac only if you turn them on.

## Fit

Use it when:

- Several coding agent sessions share one Mac and their leftovers fill the disk.
- The Mac gets hot or slow while agents work.
- You want a tool that proves the work is safe before it deletes.

Look elsewhere when:

- Your computer runs Linux or Windows: it runs on macOS only.
- You want a general cleaner for your own files, which this never touches.
- You want a packaged app: none is released yet.

It needs Node 22 or later and Swift, so install Xcode's command line tools first. To install it, clone the repository, link the command and run its setup; [the contributing guide](.github/CONTRIBUTING.md#install-and-first-run) lists each command, what it changes on your Mac, and how to turn it off and remove it. A preview command lists what a run would do and changes nothing.

## Security and limits

No account, key or password. It asks for no password and writes no sudo rule.

- ❌ deletes unsaved or unpushed git work
- ❌ touches Downloads, the Trash, browser profiles or app data
- ❌ ends or pauses your own apps
- ❌ sends counts or error classes unless you turn metrics on

By default it updates itself from a new GitHub release, checked every 5 minutes; set `"autoUpdate": false` in `settings.json` to stop that. [The commands guide](docs/commands.md) lists every command and setting, [the engine guide](docs/engine.md) its loops and logs, [the rules guide](docs/rules.md) how an item becomes a verdict, [the dashboard guide](docs/dashboard-api.md) the window's data, and [the metrics guide](docs/telemetry.md) every field counted.
