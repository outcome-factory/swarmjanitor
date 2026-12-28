# Commands, settings and removal

The reference for every `swarmjanitor` command, the files it changes, and how to turn the engine off. The [contributing guide](../.github/CONTRIBUTING.md#install-and-first-run) has the short install. Every command prints `not supported` and exits with code 78 on any system but macOS.

## Install in full

Swarm Janitor needs macOS, Node 22 or later, and `swift` (from Xcode or the Command Line Tools), which builds the kernel reader called the probe. The installed copy is a git checkout. `update` moves that checkout to the newest release tag, so it must be a clone:

```sh
git clone https://github.com/outcome-factory/swarmjanitor.git ~/.local/lib/swarmjanitor
mkdir -p ~/.local/bin
ln -s ../lib/swarmjanitor/bin/swarmjanitor.mjs ~/.local/bin/swarmjanitor
swarmjanitor setup
```

`~/.local/bin` must be on your `PATH`. The settings folder is `~/.swarmjanitor`.

## Commands that change the Mac

| Command | What it changes |
|---|---|
| `setup` | Sets `"autoUpdate": true` in `~/.swarmjanitor/settings.json`. Builds the probe at `mac/.build/release/swarmjanitor-probe` when the installed copy has none. Writes and loads the launchd jobs `io.github.swarmjanitor.engine` (starts at login, restarts when it dies) and `io.github.swarmjanitor.update` (every 5 minutes) in `~/Library/LaunchAgents`. Adds one `SessionEnd` hook to `~/.claude/settings.json`. Loads `io.github.swarmjanitor.app` when `Swarm Janitor.app` is installed. A second run changes nothing and prints `Nothing to change.` |
| `update` | Moves the installed git checkout to the newest release tag (`v*.*.*`), never to a commit between two releases. Restarts the engine when the code it started from differs from the installed copy, after building the probe again. It leaves a walking engine alone (`walkSince` in `engine.json`, under 15 minutes old) and restarts it once the walk ends. It restarts only the engine whose own files changed: a release that changes only `rust/` builds and restarts the Rust engine and leaves the Node engine running, and one that changes only the Node files does the reverse. A local edit that the release changes stops the update and is named. |
| `update --auto` | What the update job runs. It does nothing unless `settings.json` holds `"autoUpdate": true`; set `false` to turn auto-update off. |
| `engine node` or `engine rust` | Writes the `engine` key of `settings.json` and keeps every other key. `engine` alone prints the setting. |
| `metrics on` or `metrics off` | Turns the anonymous counts on or off. Off by default; every field is in [telemetry.md](telemetry.md). |
| `services restore` | Switches back everything the services guard switched off or paused. `services` alone shows what is switched. |
| `resume` | Lifts the stop that a lost canary put on removals (`~/.swarmjanitor/halt`). |
| `retire` | Removes the old tools Virama and Trash Panda if they are installed: copies their logs into `~/.swarmjanitor/old/<tool>/`, unloads and deletes their jobs, removes Trash Panda's hooks, quits and deletes their apps, and uninstalls their packages. Their own folders stay. Skip it if you never had them. |

`setup` runs the Rust engine build too. On a Mac with no Rust it prints `rust engine not built: cargo not found: the Node engine goes on` and exits with code 1; the Node engine is installed and runs.

When an installed copy updates, the engine names the commit it runs in its start line and in each self line (`commit`). A reload of a job tries its bootstrap for about 10 seconds, until launchd has let go of the old job, and a failed one names launchctl's own error. A run of `update` also loads the engine job again when its file exists but the job is not loaded, and prints `loaded the engine job again`.

## Commands that only read

| Command | What it prints |
|---|---|
| `preview` | Every act one run of both loops would make (act, item, rule, why). It does nothing. On a clean Mac it prints `A run now would do nothing.` |
| `explain <pid or folder>` | The item's rule (or `no-rule-folder`, `no-rule-process`, `none`), its owner, its verdict (`clearable`, `pause`, `backstop`, `kept`, `never`, or `not a candidate`) and why, with the number of the judge's question that kept it. It asks the same rules, judge and settings the loops ask. |
| `stats [--days <n>]` | What each rule found in the last days (7 by default), from the history file. |
| `report --since <date> [--to <date>]` | What Swarm Janitor did on this Mac from the date to now, from `~/.swarmjanitor/engine.log`: the memory-hot and CPU-hot spells (how many, the longest), the lowest free disk, the space freed, the processes ended and paused, the items removed by rule, the alerts sent, its own memory (highest and median) and CPU (mean and highest minute), and the canaries lost. `--json` prints one JSON object. |
| `report --before` | The same kind of numbers from the old tools' logs under the home folder, if you ran them. `--from` and `--to` set the window. A number no log holds prints as `unknown`. |
| `session-end --pid <pid>` | Nothing. It tells the engine a session is ending; the hook `setup` adds calls it. |
| `api-standin [<socket>]` | Serves the answers of [the API contract](api/openapi.json) on a socket with no engine, for a front end to test against. |
| `load-check` | `loaded`: the engine's modules load, and nothing starts. `update` tries a new copy with it first. |
| `help` | Every command. |

An act line in the log is `{"act":{"act","subject","target","rule","why","done","freedBytes"|"freedMb"|"refused"}}`. A folder's space is its listed size just before it went (cloned files on a Mac count in full, so the disk can get back less; `test/clone-free-space.test.mjs` measures it); a process's memory is its resident size. Each act line and each kept item also carries `maker`: `{app, company, type, source, agent, session}`, `unknown` where nothing shows it (`src/makers.mjs`; the public apps are the data file `src/makers.json`). The source and session stay in this Mac's log; metrics count only known or unknown.

The log also holds a spell line for each CPU-hot spell (`{"cpuSpell":{"start","end","lengthMs","slowed","paused","handStep"}}`), a disk line each minute (`{"disk":{"lowestBytes"}}`), a day line each day (`{"day":{"from","to","acts","unmatched"}}`, the acts summed by rule and the 5 largest folders and processes no rule matched), and one alert when free disk stays under 20 percent or the Mac stays hot for 10 minutes (at most one an hour, naming the 5 biggest holders kept and why). The start of the day, the acts summed so far and the time of the last alert of each kind are kept in `report.json`, so an engine that restarts still writes one day line every 24 hours. Alerts are for real failures only: that alert and a lost canary. An expected skip is a log line.

## Settings you can change

All files live in `~/.swarmjanitor` and are read again whenever they change. A part that does not fit is refused and named in the log, and the rest holds.

| File and key | What it does |
|---|---|
| `rules.json`: `{ "<rule>": { "on": false } }` | Switches a rule off. `marks` sets its numbers, such as `{ "orphan-headless-browser": { "marks": { "graceMinutes": 10 } } }`. |
| `rules.json`: `"protected": ["Notes Plus"]` | Adds an app that no rule ends or pauses. |
| `rules.json`: `listed-run-folders` | Names the parent folders (each at least two levels below your home) whose old run folders go: `{ "listed-run-folders": { "marks": { "roots": "/path/to/tool/runs", "idleDays": 14 } } }`. With no roots it finds nothing. |
| `settings.json`: `autoUpdate` | `true` (what `setup` sets) or `false`. |
| `settings.json`: `engine` | `node` (the default) or `rust`. See [rules.md](rules.md#which-engine-cleans-the-engine-setting). |
| `settings.json`: `boards` | A list of `{ "db": <the board's records file>, "worktrees": <its run worktrees>, "work": <optional folder per ticket> }`, absolute paths. It lets the rules tell a finished agent-board run from a live one. |
| `settings.json`: `ownerCommands` | Commands, each a list with an absolute program path first, that print `yes`, `no` or `not mine` for a path. |
| `services.json` | `"on": false` turns the services guard off, `"keep"` lists labels to leave alone, `"marks"` changes its marks, and `"contactsOff": true` also pauses Contacts. |

## Turn it off and remove it

Swarm Janitor has no uninstall command. To stop it and take it out, run these in order. The first two commands stop the jobs, so launchd does not start the engine again.

```sh
launchctl bootout gui/$(id -u)/io.github.swarmjanitor.update
launchctl bootout gui/$(id -u)/io.github.swarmjanitor.engine
rm ~/Library/LaunchAgents/io.github.swarmjanitor.update.plist ~/Library/LaunchAgents/io.github.swarmjanitor.engine.plist
rm ~/.local/bin/swarmjanitor
rm -rf ~/.local/lib/swarmjanitor
```

Then delete the `SessionEnd` hook that names `swarmjanitor.mjs` from `~/.claude/settings.json`, and delete `~/.swarmjanitor` to remove the settings and logs. If the services guard had switched anything off, run `swarmjanitor services restore` before you delete the install. If you installed `Swarm Janitor.app`, its job is `io.github.swarmjanitor.app`: stop and delete it the same way.

## Names

The package and command are `swarmjanitor`, the settings folder is `~/.swarmjanitor`, variables are `SWARMJANITOR_*`, and background jobs are `io.github.swarmjanitor.*`. The kernel reader `swarmjanitor-probe` (`mac/Sources/Probe`) is started once by the engine, which reads memory pressure and the process list from it. A probe that ends is started again; one that ends more than 3 times in a minute stops the engine. Without a probe, the engine runs on CPU and disk alone.

## Build the Mac app

`swift build --package-path mac -c release --product swarmjanitor-app` builds `mac/.build/release/swarmjanitor-app`, a menu bar item that reads the engine's `api.sock`. No packaged `Swarm Janitor.app` is released yet; `setup` loads the app's job only when `Swarm Janitor.app` is installed in an Applications folder. `SWARMJANITOR_MADE_UP=1` runs the window on made-up answers of the API contract with no engine, which shows the window with no engine.

## Releases

Each merge to main that changes what an installed copy runs (`src/`, `bin/`, `mac/` except its tests, `rust/` except its tests, `package.json`, `ops/error-tickets.mjs`; one list, `ops/release.mjs`) is released at once by `.github/workflows/release.yml`, with the next version after the newest release tag. A merge of only words, tests or CI files makes none. Two merges close together never repeat a version, since each run compares main with the newest tag. Nothing waits for a schedule; the daily run of `ci` is a safety check and starts no release. A pull request whose merge makes a release shows the job `release due` (skipped when it makes none; not a required check). A release can also be started by hand.
