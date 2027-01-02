# Logs and anonymous metrics

## Logs

`swarmjanitor run` writes one JSON line for each thing it does, to its standard output (launchd keeps it in the
engine's log file). These lines stay on your Mac.

| Line | When | Fields |
|---|---|---|
| Start | the engine starts | `start` (its process id), `commit` (the commit of its code folder, null for a package install), `probe`, `node` (its node options), `cpuMs` (the engine's own CPU time the start cost, in ms, from the process's start to this line) |
| Loop run | each fast or slow loop run ends | `loop`, `reason`, `ms`; slow and clear: `cpuMs`, the engine's own CPU time the walk cost in ms, read before and after it (its programs' time is not counted); fast: `processes`; slow: `candidates`, `cached`, `checked`, `goes`, or `paused`, or `stopped` (a stop cut the walk), and `stages`: the ms of each stage (`look` the owner readers, `roots`, `rules` each rule's finding and judging, `open` the open-file reads, `relief` the removals, `canary`, `save` the cache writes, `status`, `wait` the time given to the event loop and to a memory hold, `other` the rest), which add up to `ms`, so a slow walk names its slow stage; `rest`: why a pass ended before the walk was whole (`time`: a candidate not yet asked or waste not yet removed 2.5 seconds after its start, or 3.5 seconds after its start whatever it did then, its look or its walk over cached verdicts; `memory hot`: a pass never waits for memory), with the counts and stages up to then; the clearing after it is the same walk going on with no such limit, logged as loop `clear` with the same fields, each the part since the pass's line (no candidate is read twice), and it waits while memory is hot (`heldMs`) |
| Verdict change | hot becomes cool, or cool becomes hot | `verdict`, `was`, `memory`, `cpuPct` |
| Act | fseventsd is restarted, or folders go to the Spotlight helper | `action`, `result`; `guard`, `added`, `result` |
| Error | anything fails | `error` (the message), `class`; a removal refused for want of permission adds `next` (when it is tried again); a probe that ended adds `ended` (its exit code or signal, or `TimeoutError`) |
| Self | each minute | `self`: `rssMb`, `heapMb`, `externalMb` and `arrayBuffersMb` (memory outside the heap), `cpuPct` (that minute), `cpuMs` and `cpuSec` (the CPU time and the seconds that minute covers: the true average over lines is the sum of one over the sum of the other), `minutePct` (`cpuMs` over `cpuSec`, the share the 1 percent mark reads), `avgPct` (the same share as `minutePct`, of that line's own window), `hourPct` (the last hour), each read from the system's CPU time of the engine, its reaped programs and the probe, as the hour line is, `peakMb` (the highest since the last hour line, kept across a restart) |
| Disk hour | each hour | `diskHour`: `freePct` (now), `minPct` (lowest in the hour), `lowSec` (seconds under the low mark), `lowMarkPct` |

An error's class is `<place>:<kind>`. The place is one of `fast-loop`, `slow-loop`, `verdict`, `guard-fseventsd`,
`guard-spotlight`, `guard-services`, `probe`, `relief`, `report`, `error-tickets`, `update` (the engine could not bring the update job up to date) or `engine`. The kind is a system or Node error code (`ENOENT`, `ERR_INVALID_ARG_TYPE`),
else a standard error name (`TypeError`), else `Error`; the error-ticket watch adds `NotLoaded`, `PassFailed` and
`Stale`, and the probe `Exited` (it ended by itself or by a signal) and `TimeoutError` (it gave no answer).

## results.jsonl

`results.jsonl` in the settings folder holds the engine's own checks, one JSON line for each reading, append only, kept 60 days. It holds counts and rule names, never a path (a folder that came back holds only its last name, when safe). The check `removals` asks, ten minutes after each removal or stop, whether the item was used again. Each hour adds `{"at","check":"removals","engine":"node","n","stops"}`: `n` the removals and stops checked, `stops` how many were programs. Each item that came back, and each lost planted item, adds `{"at","check":"removals","engine":"node","fault":true,"rule","item","inputs","backSec"}`: `inputs` is what the rule saw (`kind`: `tool-server`, `program`, `node_modules`, `.build`, `cachedir`, `swift` or `folder`; `ageSec` for a program; `idle` for a folder; `last` for a folder: the last part of its path when it is 40 characters or fewer of letters, digits, dot, dash and underscore with no run of 8 digits, else left out) and `backSec` the seconds from the removal until the item came back. A folder that is there again and newer than its removal is a fault. A program that runs again is a fault when its parent is a live process other than launchd; a start with launchd as its parent is a scheduled job and no fault. The Rust engine writes the same lines with `"engine":"rust"` (no `inputs`): one look ten minutes after each act, and `n` counts the items looked at in the hour.

The check `planted-kept` adds one line each hour after the planted items are judged: `{"at","check":"planted-kept","engine":"rust|node","planted","lost","update","hot"}`. `update` is true when the engine was updated since the last check, `hot` when the Mac was hot since then. A lost item adds `"fault":true`. When the `engine` setting went back to `node` after a `rust` check, one more line `{"check":"planted-kept","engine":"rust","fault":true,"back":"node"}` is written (`plantedKeptCheck` in `src/results.mjs`). While the setting says rust the Rust engine writes the line each hour (`rust/src/plantedkept.rs`) and the Node canary idles.

The check `help` (`scripts/help-check.mjs`) adds one line for each number of the "how much it helped" panel: `{"at","check":"help","case":"space|disk-full-date|memory|hot-time|maker-share","ok"}`. `ok` is true when the script's own sum equals the panel's number; an empty number is false. Counts only.

The check `finds-finished` runs on demand with `node ops/finds-finished.mjs` (on a Mac, at least 100 finished things): it plants finished things of each kind from `test/_lib/planted/`, beside items that must be kept, runs the engine's own pass and adds `{"at","check":"finds-finished","engine":"node","cleared","missed"}`. A planted item that must be kept and was lost adds `"fault":true`. The command exits 1 on a lost item or when misses are above 5 percent; the misses by kind go to the screen, not to the file.

The check also runs by itself on a Mac that runs the engine from a git checkout holding `ops/finds-finished.mjs`. With no `findsFinished` setting, `swarmjanitor setup` and each engine start load the job (`"findsFinished": false` turns it off; `true` forces it on). The job `dev.swarmjanitor.finds-finished` runs `node ops/finds-finished.mjs --scheduled` at load and every hour (`StartInterval` 3600). Each run adds one `finds-finished` line through `src/results.mjs`. It plants its own pairs and touches no real item. It is a separate process at the lowest priority (`Nice` 15, background, low-priority disk), so the engine's pass is not slowed and the engine's memory and CPU do not count it. A run that finds a fresh `finds-finished.lock` (under 45 minutes old) is skipped; a run that fails, or goes over 45 minutes, writes no line and its cause goes to `finds-finished.log`. A Mac that is not a git checkout runs no part of this. A loaded job of that label whose plist path or program is not the expected one is loaded again from the real one. The engine logs an `alarm` line at start and each hour when the job's last exit code is not 0 or its newest `finds-finished` line is over 2 hours old. Under a test run the real `launchctl` is refused, so a test must pass a stub.

The check `score` runs by itself in the engine's hour job (src/score-check.mjs): each hour it reads the log once for the last 24 hours, keeps nothing between runs, skips the run when the last set is under an hour old, and adds one line for each of the 11 scorecard numbers: `{"at","check":"score","case","ok"}`. `ok` is true when the app and the script give the same number; an empty number is false. `node ops/score-check.mjs [--hours n]` runs the same check by hand. See docs/api/scorecard.md.

The check `outside` (src/outside-check.mjs) measures all 11 scorecard numbers for the Rust engine from outside the app: the app's number over the Node log, over the Rust log, and a reading that uses only the raw log lines and the machine (a removed folder is there again, an ended program's id runs again under its name, `footprint` and `ps` for the engine's memory and CPU, `du` for the folders left alone). It adds one line for each number: `{"at","check":"outside","engine":"rust","case","ok","reason","node","rust","outside"}`; `ok` is true when the Rust value agrees with the outside value, and an empty number is false. The 11 cases are `right`, `wrong`, `missed`, `left-alone`, `disk-freed`, `memory-used`, `processor-used`, `memory-cleared`, `programs-stopped`, `processor-recovered` and `hot-times`.

- `missed`: the walk counts every clearable folder but lists only a part of them. The outside reading is the share of the listed folders that were there at the walk (still on disk, or removed by the engine after the walk), applied to the walk's count; a count and a reading agree within 5 percent (at least 5).
- `left-alone`: `du -sk` over the folders the walk left alone (a folder inside another listed one counts in the outer one). The app's reading is the same sum over the folders the walk lists and sizes, and is empty until each of those has a size. A run sizes at most 25 folders at a time for at most 90 seconds and keeps the sizes in `outside-du.json`, so the next run goes on; the line is empty (false) until every folder has a size. It agrees with the app's number within 10 percent (at least 0.05 GB). The Rust check reads the app's number after the outside sizes are taken, so a run that sizes new folders gives both sides the same ones.
- `memory-used`, `processor-used`: the Rust engine writes its own `self` line each minute into `rust.log` (src: rust/src/selfline.rs); the scorecard reads them, and the outside reading is one `footprint` and `ps` reading of the program that holds `rust.lock` (found with `lsof`, and by its name and folder in `ps` when `lsof` names none), so they agree within a band. After a restart the app's processor share counts each `self` line for the time it covers (the first from the start), as the engine writes none during a long walk.
- `right`, `wrong`: a removal younger than 10 minutes counts as gone outside, as the engine looks at it again only then.
- `processor-recovered` and `hot-times`: the sum of `freedCpuPct` of the ended programs that stayed gone, and the count of memory and CPU spells in `rust.log` (two of one kind within 2 seconds are one).

Run it by hand with `node ops/outside-check.mjs [--hours 6|24|168|720] [--no-write]`; it exits 1 when a line is false. It also runs by itself on a Mac that runs the engine from a git checkout holding `ops/outside-check.mjs` (`"outsideCheck": false` in settings.json turns it off; `true` forces it on). `swarmjanitor setup` and each engine start load the job `dev.swarmjanitor.outside-check` (src/outside-check-job.mjs), which runs `node ops/outside-check.mjs --scheduled` at load and every hour (`StartInterval` 3600), and the engine runs it once more at the first start after an update (the commit it runs differs from the one in `outside-check.commit`). It is a separate process at the lowest priority (`Nice` 15, background, low-priority disk), so the engine's pass is not slowed and its memory is not counted; it only reads, and writes its lines through `src/results.mjs`. A run that finds a fresh `outside-check.lock` (under 45 minutes old) is skipped; a run that fails writes no line and its cause goes to `outside-check.log`. A loaded job of that label whose plist path or program is not the expected one is loaded again from the real one. The engine logs an `alarm` line at start and each hour when the job's last exit code is not 0 or its newest `outside` line is over 3 hours old.

Each pass of the Node engine adds one line `{"at","check":"full-pass","engine":"node","mb","cpuMs","afterUpdate","whole","rest"}` when it ends: `mb` the highest memory read during the pass, `cpuMs` the processor time of the engine over the pass, `afterUpdate` true for the first pass of a new engine commit, `whole` true when the pass ran whole, `rest` why it was cut short (`memory hot`, `look`, `hung`, `paused`) and null when whole. Count only lines with `whole` true. Each full pass of the Rust engine adds `{"at","check":"full-pass","engine":"rust","mb","cpuMs","cpuShare","first"}`: `mb` the peak footprint, `cpuMs` its processor time over the pass, `cpuShare` that time over the fixed mean of 29,651 ms of the 63 whole Node passes kept from before the switch (the one-hundredth bar is 296.51 ms), `first` true for the first pass after a start; a failed pass adds `"fault":true`. The Rust loop appends it beside its report file (`rust/src/fullpass.rs`).

The check `update` adds one line 10 minutes after each update that builds the Rust engine: `{"at","check":"update","engine":"rust","commit","asked":false,"boxes"}`. `boxes` is the number of macOS permission boxes shown for Swarm Janitor in those 10 minutes: the most seen in the system's window list at each 5-minute run of the update job (it never answers a box). When the window list cannot be read, the line has no `boxes`, never 0. The update reads the cached walk roots again with the new binary in place. When a root that was readable is refused (a permission question on the new ad-hoc signed binary shows as a refused read), the line has `"asked":true,"fault":true` and the update reports a problem. The line holds a commit and a flag, never a path.

The check `space-view` (`swarmjanitor space-check`, `src/space-check.mjs`) adds three lines, one for each space view: `{"at","check":"space-view","case":"agent|session|kind","ok","unknownPct"}`. It reads `status.json`, sizes again the folders of the rows that list every folder with `du`, and walks nothing else. A folder that is gone at measure time reads 0, and its row leaves both sums. A folder of the kinds no reader names (no-rule-folder, uv-cache-entries, temp-clones, private-tmp-folders, temp-entries) has the agent and session `other tool`; a folder inside any listed folder is left out of the separate measure, as the engine counts it in the outer one. A session-scratch folder has the agent `claude`; a worktree has `desktop` (under `.claude/worktrees`), `board` (under a board's folders) or `manual`. `ok` is true when the view's total and that measure agree within 5 percent and at most 10 percent of the bytes have an unknown key. `unknownPct` is the share of bytes with no agent, session or kind. The engine runs the check each hour (`spaceHour`), unless the last set is under an hour old; a fault is one log line.

## Metrics

Metrics are off until you turn them on. While they are off nothing is sent.

- `swarmjanitor metrics on` turns them on; `swarmjanitor metrics off` turns them off and deletes the install id.
- `swarmjanitor metrics` says whether they are on.
- `SWARMJANITOR_METRICS=off` in the engine's environment keeps them off, whatever the setting says.

The choice is the file `~/.swarmjanitor/metrics` (`on` or `off`). The code is `src/metrics.mjs`; a test compares it
with the field lists on this page and checks every event against them.

### What is sent

The engine sends one JSON `POST` over HTTPS to PostHog Cloud (US), `https://us.i.posthog.com/batch/`, at most once a
minute and only when it has an event: `{api_key, batch}`, each entry `{event, distinct_id, timestamp, properties}`.
A send that fails is dropped and never tried again. Each send is one run of the system's `/usr/bin/curl`, with the
JSON on its standard input, so the engine never loads node's own HTTP and TLS code.

#### Properties on every event

| Property | Value |
|---|---|
| `product` | `swarmjanitor` |
| `schema_version` | `1` |
| `$process_person_profile` | `false`: PostHog builds no person profile |
| `$geoip_disable` | `true`: PostHog looks up no location |

#### `engine_started`

| Property | Value |
|---|---|
| `version` | the swarmjanitor version |
| `probe` | whether the kernel reader started |

#### `usage_hourly`

Once a hour, and at a stop. Every count covers the time since the last send, so counts add up over events (the `_max`
and `_peak` values are the highest in that time). Every value is a count or a time in whole numbers, a yes or no, or a version.

| Property | Value |
|---|---|
| `version` | the swarmjanitor version: the release the engine's code holds |
| `new_install` | whether this install made its id within the last day (a yes or no; the id counts installs, and the distinct ids PostHog holds count unique users) |
| `diag_schema` | `1`: the version of the fault report's shape (the `$exception` event below) |
| `minutes` | the minutes the counts cover |
| `fast_runs` | fast loop runs |
| `fast_ms_max` | the longest fast loop run, in ms |
| `slow_runs` | slow loop runs |
| `slow_ms_max` | the longest slow loop run, in ms |
| `slow_ms_total` | all slow loop runs together, and the clearings after them, in ms |
| `slow_paused` | slow loop runs that deleted nothing while fseventsd was over its mark |
| `candidates` | items the slow loop's finders named |
| `checked` | items whose kept verdict was not cached |
| `goes` | items that may go |
| `hot_changes` | times the verdict became hot (a return to hot within a minute of cool is not counted) |
| `cool_changes` | times the verdict became cool |
| `fseventsd_restarts` | fseventsd restarts |
| `fseventsd_restart_fails` | fseventsd restarts that failed |
| `spotlight_checks` | Spotlight checks |
| `spotlight_adds` | folders the Spotlight helper took |
| `spotlight_add_fails` | folders the Spotlight helper did not take |
| `errors` | error lines |
| `rss_mb_peak` | the engine's highest memory, in MB |
| `acts_known` | acts done whose item has a known app (a yes or no only: never the app, its company, source, session or path) |
| `acts_unknown` | acts done whose item has no known app |
| `runs` | fast and slow loop runs |
| `hot_spells_ended` | times the verdict went from hot to cool |
| `agents_run` | acts done on items an agent left (a count only: never the app, source, session or path) |
| `fleet_size_max` | the most processes the engine read in one fast run |
| `gb_freed` | the disk space the removals freed in that time, in whole gigabytes (rounded down; 0 when nothing was freed); a size only: never a path, name or file list |

#### `$exception`

The fault event. At most once a hour for each error class. PostHog's error tracking keeps one issue for each class. It holds a cause class and a code place (`<place>:<kind>`), never a message, path or name; its shape is `diag_schema` 1.

| Property | Value |
|---|---|
| `version` | the swarmjanitor version |
| `error_class` | the class, `<place>:<kind>` |
| `place` | the place part of the class |
| `$exception_fingerprint` | the class |
| `$exception_list` | one entry: `type` and `value` are the class, `mechanism` is `{handled: true, synthetic: true}` |

A value that is not of the kind listed is left out.

### Never sent

A path, a folder or file name, a process name or command, a repository, a session, an error message, an account or
an email address. Every value is a number, a yes or no, a version number or a word from the fixed lists above; the
code drops anything else.

## The id

`distinct_id` is a random UUID made on your Mac at the first send and kept in `~/.swarmjanitor/metrics-id`. It names
nobody by itself. Turning metrics off deletes it. PostHog's servers see the connection's IP address while they handle
the request; `$geoip_disable` stops any location lookup.

## Where it goes

A PostHog Cloud (US) project the maintainer runs. The key in `src/metrics.mjs` is PostHog's public, write-only project
key: anyone can read it, and it can only add events. There is no PostHog SDK and no automatic capture.

Each new error class opens one fix ticket for the maintainer. `ops/error-tickets.mjs` runs each hour on the
maintainer's own machine, never on yours: it reads, with a read-only key, the error classes PostHog holds for Swarm
Janitor, and files one ticket for each class that has none. The ticket's title holds the class marker
`[sj-error <class>]`, so a class that comes back is not filed again. Only a value of the `<place>:<kind>` shape is
filed. The loop holds no key: it reads both keys when it runs.

The maintainer's `settings.json` turns it on:
`"errorTickets": { "parent": "<issue>", "posthogKeyRef": "<op ref>", "linearKeyFile": "<absolute path>", "env": "NAME=value" }`
(`env` is optional). `swarmjanitor setup` then loads the job `dev.swarmjanitor.error-tickets`, and the engine checks
it at start and every hour: it loads a missing or unloaded job again, and logs an unloaded job, a failed pass and no
pass for 3 hours as the classes `error-tickets:NotLoaded`, `error-tickets:PassFailed` and `error-tickets:Stale`. Each
goes to PostHog like any other class, so the loop files its ticket, or the class stays unticketed where the
maintainer's proof check counts it. A Mac with no `errorTickets` runs no part of this.

The Rust program `errtickets` (`rust/src/errtickets.rs`, `rust/src/bin/errtickets.rs`) makes the same pass with no Node on the path: `errtickets run|install [--parent <issue>] [--posthog-key-ref <op ref>] [--linear-key-file <path>] [--dry-run]`. It reaches both hosts with `curl`, with its settings on standard input so a key is never in a process list, and it takes the classes, the cap of 5 tickets a pass and the retries of the Node job. One rule is new: it reads the parent's state first, and a parent that is completed or canceled gets no ticket; the pass prints `"parentClosed":true` and a note in its log line. With no `--parent` it files under the open nit outcome of Swarm Janitor. Its cases are in `rust/tests/errtickets.rs`. While the `engine` setting names Rust and the program is built, `swarmjanitor setup` installs `errtickets` from the `errorTickets` setting in place of the Node job, and the Node engine runs no ticket pass.

The Rust program `checks` (`rust/src/bin/checks.rs`) runs the other hourly checks with no Node on the path and in a process of its own, so the watcher's memory and processor time do not grow: `checks run <finds-finished|outside|scores|space|help|history-hours|splits|fresh-install|all> [--dir <settings folder>] [--hours <n>]`. Each check appends the same fields as before to `results.jsonl` and prints its lines; its modules are `rust/src/chk_finds.rs`, `chk_outside.rs`, `chk_scores.rs` and `chk_totals.rs`, and each has a test that runs one hour of saved data and compares every line with the line the Node check wrote for it (`rust/tests/chk_*.rs`). `checks install` loads the hourly agent `dev.swarmjanitor.checks` and takes down the two Node agents it replaces; `swarmjanitor setup` runs it while the setting names Rust. `day-runs` (`chk_dayruns.rs`) adds one `{"at","check":"day-runs","ok"}` line an hour: `ok` is true when a `full-pass` line of the Rust engine without `fault` lies in the hour before the run, and a run under 55 minutes after the last line adds none. The outside check in `chk_outside.rs` uses no module of the cleaning. The check `fresh-install` (`chk_fresh.rs`) installs the newest release tag in a made-up home folder (`setup` with no input), starts the engine there, plants an orphan headless browser and appends `{"at","check":"fresh-install","ok","reason"}`: `ok` is false for a failed install, an install that asks or runs past 10 minutes, and an item still standing 10 minutes after the install. A scheduled run reads at most once a day, as the last check of the hourly agent; it removes its folder and stops what it started on every ending. The Node engine runs no hourly check while the setting names Rust.

## Checking `hot_changes` against the system

`node ops/pressure-compare.mjs sample --out <file> --hours 6` runs on a Mac and writes one line each second of memory pressure and CPU, read by its own `sysctl` and `ps` calls. `node ops/pressure-compare.mjs compare --samples <file> --log <engine log>` counts the hot spells in the samples by the engine's rule and the verdict lines the engine logged over the same hours, and says whether the two counts differ.
