# Rules, owners and the judge

The reference for how a candidate becomes a verdict and then an act. The [README](../README.md) lists what is cleared and what is never touched.

## Owner readers

Every rule and the judge ask the same readers (`src/owners/`) whether a thing's owner is over: yes, no or not mine.

- **Desktop app sessions:** the Claude desktop app's session records. An archived session is over; a session with no
  process is paused, and keeps its things.
- **Headless sessions:** Claude's per-process session files (`claude -p` jobs).
- **Board runs:** the setting `boards` in `~/.swarmjanitor/settings.json`, a list of
  `{ "db": <the board's records file>, "worktrees": <its run worktrees>, "work": <optional, its folder per ticket> }` (absolute paths). The engine reads it again
  whenever it changes and gives it to the process rules on each fast-loop pass; an entry that is not two absolute
  paths is refused and named in the log.
  A running or waiting run keeps its worktree; a done, failed or cancelled run is over.
- **Owner commands:** the setting `ownerCommands`; each prints `yes`, `no` or `not mine` for a path.
- **Processes:** from the process list alone. A process whose parent or session process is gone is over, so a record
  reader that fails never blocks memory relief.

A record that vanished is never taken as over. A reader that cannot read its records keeps everything it would decide.
A thing no reader knows goes only once it is unchanged since the last restart or for `idleDays` days (7); while free
disk is under the low mark (20 percent) one day is enough, since a swarm leaves tens of gigabytes a day in the temp
and scratch folders and a Mac seldom restarts. The backstop is asked before the walks of the in-use, unsaved-work and
safe-to-touch questions, and the file flags (one `find` each) only for a folder every other question lets go.

## What it clears, in short

The kinds of leftover and when each goes. The sections below name every rule and its marks.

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

## Rules

Each rule is one file in `src/rules/`, and both loops run every one: the fast loop the process rules on each
process list, the slow loop the folder rules. A rule describes a kind by its shape and ownership, never by a list of
names. It says what it finds (`find`), how its owner is read (`owner`: the session readers, the parent process, or
none), when it counts as idle (`idle`), whether it can be rebuilt, what to do (`remove`, `end`, `pause` or `name`),
its default marks and its default switch. The contract is at the top of `src/rules.mjs`. Adding a rule for everyone
is one pull request with the rule file and its tests; the engine does not change.
Its pull request also adds the rule's planted pair to `test/_lib/planted.mjs`: one finished item and one item to
keep, made real on the Mac. `test/every-kind.test.mjs` runs each rule's loop on its pair in CI on macOS, and checks
that the finished item is removed or ended and the one to keep stays; a rule with no pair fails it.

`~/.swarmjanitor/rules.json` switches rules and sets their marks, and is read again whenever it changes:

```json
{ "orphan-headless-browser": { "on": false, "marks": { "graceMinutes": 10 } } }
```

`listed-run-folders` clears the old run folders a tool leaves in a folder you name. It finds nothing until you list the
parent folders, each at least two levels below your home folder:
`{ "listed-run-folders": { "marks": { "roots": "/path/to/tool/runs:/path/to/other/runs", "idleDays": 14 } } }`.
Each folder right inside a root is judged like a temp entry: old, unused, named by no process, no unpushed git work.

`finished-board-runs` sorts the folders an agent board keeps for its runs into finished and live, by the board's own
records (the `boards` setting). A run that is done, failed or cancelled lets its folder go once nothing uses it and no
git work in it is saved only there; a running or waiting run keeps its folder, and so does a folder no run names. It
looks inside a repository folder one level down. A linked git worktree stays with the `worktrees` rule. With no board set
it finds nothing.

`closed-ticket-folders` clears the folders a board keeps per ticket (the `work` of a `boards` entry, folders named by
ticket id such as `oss4507` or `oss-4507-job`). A folder whose ticket is closed (stage `done` in the board's `tickets`
table) goes once nothing uses it and no git work in it is saved only there. A folder of an open ticket stays, and so
does one whose ticket the board does not know; the report names it. With no `work` folder set it finds nothing.

A rule file that does not load, or a part of `rules.json` that fits no rule, mark or type, is refused and named in
the log; the engine runs the rest.

## Relief

What the judge lets go goes through relief (`src/relief.mjs`), in this order, on every run of either loop:

- **All waste, largest first, hot or cool:** a thing whose owner is over, or that cannot be rebuilt. No per-run cap.
- **Then, only under pressure, rebuildable things, largest first:** memory pressure or hot CPU for the fast loop, low
  disk for the slow loop. It stops as soon as the pressure is back under its cool mark; the mark counts only after
  1 minute back under.
- **CPU heat: bulk work is lowered and paused by the bulk-work rules.** While CPU is hot, `lower-bulk-work` lowers the
  processes of a bulk run (the bulk list) and `pause-bulk-work` pauses the newest run, both through the one judge. The
  engine, its probe, a program that listens on a port or a local socket, and a run that holds one are never touched,
  and nothing is ended for heat (`src/rules/`, `src/heat.mjs`).
- **Paused and slowed work resumes when cool.** The list is kept in `~/.swarmjanitor/paused.json`, so a restart
  resumes what the last engine left paused or slowed.
- **Respawning:** anything that comes back within 10 minutes of being ended (a process with the same command, a
  removed folder that is there again), by any rule, is respawning, kept in
  `~/.swarmjanitor/respawning.json`, and only named for a day. The dev-caches rule skips a cache under 1 MB. A list an older engine wrote (bare names) is dropped.

Every act goes through one queue, one at a time (`src/act.mjs`). A process is ended by its id and start time (asked to
stop, force-ended after 10 seconds), and paused (SIGSTOP), slowed (background priority), lowered (`renice 20`) or
resumed the same way: an id the system gave to another process since is never touched. A folder is removed only while
it is the folder that was judged, after a fresh check of its saved work. Each act is one log line, done or refused,
with what it freed: `{"act":{"act":"end","subject":"process","target":"4242 (node)","rule":"...","why":"...","done":true,"freedMb":310,"freedCpuPct":87.5}}` (on `end` and `pause`, `freedCpuPct` is the process's CPU at the reading judged, in percent of one core, `null` with no reading).

The process rules that ship, each ending what it matches (marks in brackets):

| Rule | Ends | Keeps |
|---|---|---|
| `orphan-headless-browser` | a browser started headless or by a test with a temporary profile, whose parent is gone (`graceMinutes` 5) | one whose test or tool still runs |
| `gone-session-leftover` | a process tree an agent session started through its shell or from its scratch folder, once the session is gone (`graceMinutes` 2) | a tree under a live session |
| `unconnected-tool-server` | a tool server a package runner (npx, uvx and kin) started, whose client is gone (`graceMinutes` 2) | one whose client runs |
| `idle-dev-server` | a dev server (a serve command listening on a TCP port) whose CPU time showed no request for `idleMinutes` (60) | one that served a request, or holds a live connection |
| `quiet-headless-job` | a headless agent job (by its session file) with no transcript output for `quietMinutes` (30) and no live board run | a job a live board run owns; every job when no board is set |
| `gone-job-app` | a process whose program (or script) sits in a board run's worktree, once that run is over (`graceMinutes` 2) | one whose run is live, a folder no run names, and every one when no board is set |
| `orphan-test-run` | a test process (a test file, `--test`, a test runner's worker) whose runner is gone (`graceMinutes` 2) | one whose runner runs |
| `idle-simulator` | a booted device simulator no process outside its own tree named for `idleMinutes` (30) | one a session used |
| `dead-test-runs` | a `node --test` run left by a Claude Code session that has ended, with its session's marks on every process above it | one whose session still runs |
| `idle-tool-servers` | a tool server copy an agent session started, over `idleMinutes` (10) old, that never connected while another copy with the same command line did | the copy that connected |
| `runaway-agent-command` | one command an agent's shell started that holds over `sharePercent` (40) of the Mac's memory while memory has been critical for `criticalSeconds` (20), and holds no unsaved work | every other command, and one with unsaved work |

The protected list below wins over every rule. A process no rule matches is never ended: the fast line names the five
largest (`unmatched`, a safe name and its memory), so new rules get written.

## What no rule touches

The judge asks both before any rule's own checks (`src/protected.mjs`).

- **Never reached, in code:** the Downloads folder, the Trash, browser profiles, app data (`~/Library/Application
  Support`, `Containers`, `Group Containers`) and Claude's session history. A folder inside one, or holding one, is
  kept, and no setting changes this.
- **The protected list, in the rules config:** processes no rule ends or pauses. The shipped list (`protected` in `src/facts.json`)
  holds the owner's apps (a program in an Applications folder, not started headless), open Claude sessions and the
  Outcome Factory engine, each session and the engine with every process under it. In a memory spell only, a rule
  marked `inSessions` (idle tool servers) reaches under a session, as a rebuildable thing; the session, the engine
  and the apps themselves are never touched. Add an app in `rules.json`, read
  again whenever it changes:

```json
{ "protected": ["Notes Plus", "modelserver"] }
```

  A name matches a program inside `<name>.app` or a program named `<name>`. The file only adds to the shipped list, so
  quitting the owner's own apps is never an act.

## The judge

<img alt="Every folder and program faces five questions in order: protected, owner alive, in use, unsaved work, idle enough. A yes keeps it, and only an item that passes all five is cleared." src="images/judge.svg" width="900">

One judge decides every candidate, folder or process, by the same questions in order. The first keep wins, and a
check that fails or cannot run keeps. Each verdict carries its reason and the number of the question that kept it.

1. Can its owner be read?
2. Is its owner alive? (No owner known: the backstop decides at question 7.)
3. Is it in use now? (A process inside, a file open inside, a process that names it, a lock.)
4. Does it hold work saved nowhere else? Checked by its kind with plain git, and no host is asked: a git checkout
   with changes, no remote, or commits no remote that still exists holds (a folder remote that is gone, or a host
   remote with no tracking branch left, holds nothing); a plain copy whose files match no pushed commit. A cache goes
   by being rebuildable (question 8).
5. Is it protected? (What no rule touches, above; asked first, since it costs no probe.)
6. Is it safe to touch? (A plain folder, the user's own files, nothing the system protects, nothing on another volume;
   a process of this user, never the system's.)
7. Has it been idle past its rule's mark? With no owner known, a folder must also be unchanged since the last restart
   or for `idleDays` days.
8. Can it be rebuilt? Then it goes only under pressure (low space for a folder, hot memory for a process).

Waste (its owner gone, or idle with nothing unsaved) goes on every run. A process whose owner is alive is never ended,
even when rebuildable: it is paused while CPU is hot or once a memory spell has lasted 2 minutes, else kept. Every folder right inside the temp folder, Claude's
scratch folder and the code folders is judged even when no rule matches (`no-rule-folder`, by the owner questions and
the backstop); a process of this user that no rule matches is only named (`no-rule-process`).

## The acts

Each act is aimed at the exact item the judge decided (`src/act.mjs`), and acts run one at a time, through one queue.

- **End a process:** by its id and its start time, so an id the system gave to another process since is never
  signalled. It is asked to stop; one still running as the same process after 10 seconds is force-ended.
- **Remove a folder:** only while it is the folder that was judged (the same inode and times), and only when the
  judge, asked again just before, still lets it go, its saved work checked by its kind (question 4).
- **Pause, slow, lower, resume:** a process, by its id and its start time.

#### Which engine cleans: the `engine` setting

Every release ships both engines, the Node engine and the Rust engine (`rust/`), and one setting picks the one that
cleans: `"engine": "node"` (the default) or `"engine": "rust"` in `~/.swarmjanitor/settings.json`, or the command
`swarmjanitor engine rust` and `swarmjanitor engine node`; `swarmjanitor engine` alone prints the setting. If the Rust
engine removes something it should not, or stops, set it back to `node`: no build and no download.

- Both engines read the setting again at the moment of each act, under one lease (`~/.swarmjanitor/act.lease`), and
  do the act only while the setting names them. A switch waits for the act in progress, and once it returns the other
  engine starts no act, so the two never clean at the same time, also during the switch.
- The switch writes one key of `settings.json` and keeps every other key, the logs, the day in progress and the alert
  hour. A `settings.json` that is not a JSON object is never overwritten.
- The Rust acts (`rust/src/act.rs`) are the five acts above with the same checks. The Rust engine's loop does not call
  them yet; until it does, the Rust engine only reads and logs.
- A Mac with no Rust and no Node can run the release binary `swarmjanitor-rs`: it links only system libraries, and the
  `mac` job of CI runs it with neither on the path.
