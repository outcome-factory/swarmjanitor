# Contributing

Commands, install steps and checks for people who run or change Swarm Janitor. The [README](../README.md) says what it does. The agent rules sit in [AGENTS.md](../AGENTS.md); every command and setting is in [the commands guide](../docs/commands.md).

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

## Turn it off and remove it

```text
launchctl bootout gui/$(id -u)/io.github.swarmjanitor.update
launchctl bootout gui/$(id -u)/io.github.swarmjanitor.engine
rm ~/Library/LaunchAgents/io.github.swarmjanitor.update.plist ~/Library/LaunchAgents/io.github.swarmjanitor.engine.plist
rm -rf ~/.local/lib/swarmjanitor ~/.local/bin/swarmjanitor
```

The first two lines stop both jobs, the third deletes their files and the fourth deletes the program. Then delete the session-end hook that names `swarmjanitor.mjs` from Claude's settings, and the folder `~/.swarmjanitor` if you want the logs gone. [The commands guide](../docs/commands.md#turn-it-off-and-remove-it) has the details.

## Checks

Tests and lint run as [AGENTS.md](../AGENTS.md#commands) lists them. `node --test test/readme.test.mjs` checks the README order and every link in the pages.
