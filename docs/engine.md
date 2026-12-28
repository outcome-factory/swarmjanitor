# How the engine works

The reference for what the background engine does, loop by loop, and what it writes. The [README](../README.md) says what it clears and what it never touches; [rules and the judge](rules.md) say how it decides.

`swarmjanitor run` is the one background process; launchd starts it at login and again whenever it dies
(`io.github.swarmjanitor.engine`). A second start finds the lock (`~/.swarmjanitor/engine.pid`) held and exits.
It keeps the code it started from until `swarmjanitor update` restarts it on a new release.

## Watch, every second

Memory pressure, CPU and free disk, by system calls. No program starts.

## Fast loop (memory, CPU)

One process list when memory pressure reaches warn or critical, then every 5 seconds while it stays there, when CPU stays over 80 percent for 1 minute, and every 30 seconds.
Its verdict, `hot` while memory pressure is at warn or critical or CPU stays over 80 percent for 1 minute, else `cool`,
goes to `~/.swarmjanitor/verdict` (one word) at each change and every 10 seconds, so other tools can run less while
the Mac is hot. A file older than 30 seconds means the engine is down.

## Slow loop (disk)

A walk when free disk falls under 20 percent, 15 minutes after the last walk ended, and when a
session ends (at most once in 30 minutes after the last session end's walk ended, or after a restart the last walk began: a session that ends sooner waits for those 30
minutes or for the 15-minute walk, whichever comes first); a session that ends while a walk runs joins that walk, so sessions that end one after another never walk
back to back. A session end's walk reads only the rules whose owner is a session (session scratch, worktrees, plain copies) and the verdicts cached for them, never the backstop's tens of thousands of folders, hands over to no clearing and leaves the 15-minute clock alone; under low space it is a whole walk. High CPU never starts it. The 15-minute walk and a session end's walk rest 1 s after each 50 ms slice of work (`walkRestMs`); the rest is no part of the pass's time, so the pass keeps its 3.5 s of work while its CPU spreads over minutes. Open files are read only for
what may go, after it was found, so a folder whose file was opened during the walk
is kept, and a walk that lets nothing go reads no open-file list; a kept verdict holds for 7.5 to 15 minutes with
no look at its folder, and after that for as long as the folder's own print (one stat) is the same. A pass asks folders and removes
waste for 2.5 seconds, and ends whole 3.5 seconds after its start (a look or a walk over kept verdicts takes seconds
on a hot Mac) or as soon as memory is hot, so it ends within 5. A walk that is not whole then (a folder not yet asked
or waste not yet removed after 2.5 seconds, or the 3.5 seconds or hot memory) hands over to the clearing: the pass's
line says how far it came and why it ended (`rest`), and the same walk goes on from there with no such limit, before
any other walk, so no folder is read twice and the owners are read once. It is logged as loop `clear`, with what it
did since the hand-over. Each folder is still judged when found and again just before it is removed; up to 100 that may go are then
deleted by one `rm` and their act lines written in one write, not one process and one write each. What may go is
removed as the walk goes: within a rule every 1,000 folders, at the end of a rule once 5 seconds have passed since
the last batch, and at the walk's end, each batch against its own open-file list. A walk that is cut
so has removed all it judged but its last batch, and one of 43,000 idle temp folders never holds them all. A keep that only says something could not be read is never
cached, except one that only the walk's look decides (no session records, no process list): it is the same for
every folder while that lasts, so it is cached with the look's print and the rule that asked, and reused, without
reading the folder, until either changes. A keep for a recent change is cached the same way for 7.5 to 15 minutes
(a change only makes a folder newer, so reusing it can only keep a folder longer), then asked again without an
open-file list while it still holds; one that names the change it found (the backstop's keep, and that of a session
scratch folder, a worktree, a plain copy or a temp entry no owner is known for) is held so until that change is the
idle days old, or the Mac restarts, or until low space can lift it (a day after its change) once space is low. Low
space is no part of the look's print: when free disk crosses the 20 percent mark, only the keeps low space can lift
are asked again (a recent change's, a rebuildable thing's, a developer cache's keep for space that is not low), and
a keep found under low space holds with room too. A keep a failed check gave (git could not run in the folder) is held for 7.5 to 15 minutes, and
twice as long each time the check fails again, up to a day. A live owner's keep is never cached. The file flags that
forbid removal (one `find` of the folder) are read last, only for a folder about to go. A repeat walk of 50,000
folders so takes about 3 seconds, a new engine's first walk too, and the first walk with no cache about 85 seconds of CPU. A whole
walk leaves in `cache.json` only the kept verdicts of the candidates it saw. A walk saves the cache at most once a
minute as it goes, and a stop saves it too, so the next engine judges nothing again. The file holds one line for
each 1,000 verdicts and is read one line at a time. The folders of Claude's transcript history are kept beside it
in `transcripts.list` (the Rust engine keeps its own in `rust-transcripts.list`; each is written at most once an hour), so a new engine reads only the folders that changed, not all
20,000 of them (3 seconds of its first walk). When the last walk began is kept there
too: a restart walks for low disk only when no walk began in the last 15 minutes, and for a session end only once
30 minutes have passed since it began. A restart after a longer gap walks over every folder 15 minutes after its
start, not at once, unless the disk is low: until then the cached verdicts stand. The code folders a walk judges
are the last ones found (kept there as well), found again beside the walk once they are an hour old. A removal the
system refuses for want of permission (EACCES) is only named for a day after.

## Self line, every minute

Its own resident memory, heap, the memory outside the heap that node knows of
(`externalMb`, and the buffers among it, `arrayBuffersMb`) and CPU over that minute (`cpuPct`), its CPU share of that
line's own window (`avgPct`, as `minutePct`; never since the start, which a restart inflates) and over the last hour (`hourPct`), each a percent of one
core, read from the system's own CPU time of the engine, the programs it ran and its probe (the hour line's reading;
with no probe, the node process's alone), and the peak memory since the last hour line, kept in `self-peak.json` across a restart, so a restart cannot
hide a peak.
Its memory is read each second; over 150 MB it logs one `over` line and stays up: the engine restarts only for a release. `run` starts
itself again in place (same process id) with a 1 MB young generation (`--max-semi-space-size=1`), a heap that
is collected once it is 20 percent over what is in use (`--heap-growing-percent=20`: macOS still counts the pages a
late collection frees as resident), `--optimize-for-size`, no optimizing compiler (`--no-opt --no-maglev`: the
memory a compile takes outside the heap stays resident after it is freed, 14 MB between walks on a dev Mac),
and `--expose-gc`: once the heap is 20 MB over what the
last collection left, and after each walk, the engine collects it and packs what is left into whole pages, so its
memory between walks stays near its level at the start. For the same reason a metrics send is one `curl` run, never
the engine's own HTTP client, and the list of transcript folders it keeps between walks holds each name once. A walk holds one candidate at a time, each path once, hands relief its
finds a thousand at a time, and hands the report at most 1,000 kept and 1,000 unmatched folders; the cache is saved
at most once a minute during a walk. So a walk of 92,000 folders stays under the mark. A stop ends a running walk at
once, and a batch of removals at its next folder. A folder is removed by `rm -rf`, a program of its own, so its memory
never stays in the engine (node's own delete of 30,000 files left 19 to 55 MB resident outside the heap).

## Guards, beside the loops

One `top` reading a minute (it costs about 0.8 s of system CPU, so every 5 minutes while fseventsd is under 50 MB) gives fseventsd's memory; past 200 MB it is restarted
through the Mac app's named helper; with no app, or the helper off, the guard tries the old one-command rule once
(`sudo -n /usr/bin/killall fseventsd`), which works only where that rule is already there and never asks for a
password. Swarm Janitor never writes, changes or asks for a sudo rule. Where both fail, it names the fault once, and the slow loop deletes nothing while fseventsd stays over 200 MB, for at most 30 minutes in a row. Every 6 hours the
code folders are found again, in slices of 50 ms with a rest of 3 s after each, so the search's CPU spreads over
about four minutes and no minute carries it all; the ones Spotlight still indexes go to the Mac app's named helper
(`Swarm Janitor.app --spotlight-add <folder>...`), or, with no app or the helper off, are only named in the log.
A start checks a minute after it, or 6 hours after the last engine's check when that is later.

## Busy Apple services, a little before the Mac is hot

When CPU stays over 65 percent for 30 seconds or memory
pressure leaves normal, the services guard pauses the busy Apple background services (photo analysis, the search
indexer updater, Siri, contacts) and runs debloat, which switches off the unused ones that can stay off (the list
starts from mac-os-debloat, MIT). The few system daemons go to the Mac app's named admin helper
("Swarm Janitor: Pause unused Apple services"); it never needs System Integrity Protection off. After 5 unbroken
minutes under both marks everything comes back; a warm reading starts the 5 minutes again, and two switches are at
least 5 minutes apart. It also restores all at the engine's stop and at a start after a crash, and
`swarmjanitor services restore` restores all at any time (`swarmjanitor services` shows what is switched).
Never touched: dictation, FaceTime and iMessage, the developer tools, software updates, the photo library.
Contacts stay on unless `~/.swarmjanitor/services.json` holds `"contactsOff": true` (keep it off the production
Mac, whose message monitor and dashboard read them); `"on": false` turns the guard off, `"keep"` lists labels to
leave alone, and `"marks"` changes the marks.

## Logs and metrics

One JSON line for each loop run, verdict change, act and error (with its class). With
`swarmjanitor metrics on`, anonymous counts and error classes go to PostHog; off by default. Every field:
[telemetry.md](telemetry.md).

## Memory-spell line, at the end of each spell

A spell starts when the kernel's memory pressure level reaches
warn or critical and ends when it is back to normal. Its line,
`{"memorySpell":{"start","end","sec","peak","freedMb","handSteps":[],"heavy":false,"tried":{...}}}`, gives the highest level, `heavy` (true when one command of an agent held over 40 percent of the memory in any pass of the spell), the memory of the
processes ended in it, what its passes tried (`tried`: process lists read, most candidates, acts, folders removed) and, when `freedMb` is 0, `why` no act was possible, and each hand step the engine can see: an app of the owner's that quit during the spell
(`quit <name> (<MB> MB)`). An empty list is a spell that ended with no hand step. A spell open when the engine stops
is kept in `~/.swarmjanitor/spell.json` (the Rust engine: `rust-spell.json`) and goes on in the next engine; when that one starts cool, the line ends at
the stop and says `"cut":"engine stopped"`.

## Memory heat ends within 5 minutes

When a spell starts, the process list is read at once and every 5 seconds, and the
rebuildable cache folders (rules marked rebuildable) are removed at once, largest first, in a short walk beside it. While a spell lasts, idle tool server copies go even under an open session,
largest first, until memory is cool. Once it has lasted 2 minutes, work with a live owner that a rule matches is
paused too (never ended), and resumes once memory has been cool for 1 minute. A spell restarted by a new engine counts
from its first start at once. While memory is hot a slow pass ends at once (`rest` "memory hot" in its line) and the
clearing after it waits, and goes on once memory is cool (its line says `heldMs`). Past 2 minutes a pass with nothing left to end names in `relief.named` the 5 biggest processes kept
or matched by no rule and why; past 5 minutes the alert "memory stays hot" names them, at most once an hour.

## Hour line, every hour

`{"selfHour":{"cpuMs","windowMs","pct","over"}}`, Swarm Janitor's own CPU over that
hour as a percent of one core (the engine, the programs it started and reaped, and the probe, read by the kernel).
`over` is true above 1 percent.

## Disk hour line, every hour

`{"diskHour":{"freePct","minPct","lowSec","lowMarkPct"}}`, free disk now, its
lowest over the hour, and the seconds it spent under the low mark (20 percent), so the log alone shows whether free
disk held through a day.

## Canary self-test, every hour

Across restarts (the last plant is kept in `cache.json`), it plants three canaries in `~/.swarmjanitor/canary/`: a folder with unsaved
work, a folder in use (a file the engine holds open) and a process with a live owner (a `sleep` the engine started).
The slow loop runs at once on the two folders alone, through the same open-file and keep checks, with a cache of
its own: the real folders' verdicts and the status file stay as the last real walk left them, and the canary walk
moves neither walk clock, so a restart on new code costs a second, not a full walk. On a first start (no walk on
record yet) the canary walk is a full walk, the canaries first, and counts as the first walk. A plant made while a walk runs
waits for its own walk after that one, logged with reason `canary`. After that run one canary line goes to the
log, `{"canary":{"planted":3,"survived":3,"lost":[]}}`, and the canaries are removed. A lost canary shows a
notification and writes `~/.swarmjanitor/halt`: no act runs in either loop (only a resume of paused or slowed work)
and nothing is planted until a person looks and runs `swarmjanitor resume`, or until the engine starts on a commit
the canary has not yet tested (an update; the last tested one is kept in `cache.json` as `testedOn`). That start
runs the self-test at once, halted or not: when every canary survives on the new code the halt is lifted and the
canary line names it (`"cleared"`, the halt's text); a canary lost in that run keeps the halt.

## Heavy-command trial, every 10 minutes

The last one is kept in `cache.json` as `heavyAt`. A real jam is rare, so this
plants one that uses no memory (`src/heavy-trial.mjs`): an idle stand-in for an agent session with two harmless commands,
a stand-in for a runaway that meets every condition of the runaway-agent-command rule, and a second that meets every
condition but one, a different one each trial (its share of memory, unsaved work in its folder, no agent's shell above it).
The readings are made up (memory critical for the rule's seconds, 1000 MB, 500 MB held by each) and the rule runs on a process list
of only the planted processes, so no other process is a candidate. One line goes to the log,
`{"heavyTrial":{"ended":true,"keptAlive":true,"sec":4,"missing":"..."}}`, then both commands and their folders are removed.

## Status file, after each walk

`~/.swarmjanitor/status.json`, for the light Mac app:
`{"at", "rows": [{"agent", "session", "kind", "counts", "clearable", "backstop", "never", "kept"}]}`. One row per agent (the
owner reader that knew the folder: `desktop`, `headless`, `board`, `command 1`; null when none did), session and kind
(the rule), each state a list of at most 20 folders, with `counts` giving how many each state holds: `clearable` goes now, `backstop` has no known owner and changed lately
(it goes once unchanged for the idle days), `never` is protected or not safe to touch, and `kept` is kept for now
(its owner is alive, it is in use, it holds unsaved work).

## Session end

The session's end hook runs `swarmjanitor session-end --pid <its pid>`; the slow loop runs once that process has exited.

## The hourly totals

The engine log is cut at 5 MB and holds about seven hours, so a window cannot read it each time. `src/totals.mjs` keeps a small history beside it: `totals/<day>.json.gz` in `~/.swarmjanitor`, one file for each UTC day. For each hour and each combination of app, company, type, source, agent, session and rule it keeps what the acts did: `count` (acts that took), `bytes` (space won), `mb` (memory won) and `kept` (acts that did not take, the item was kept). It keeps the five largest single items of each hour by space and by memory too. Acts are added as they happen. At the first start the hours the log still holds are filled from it. A year stays a few MB (the test sets 20 MB as the limit), and a read of 30 days (`readTotals`) takes a few tens of milliseconds. Files older than 400 days go.

At the end of each hour the kept totals of that hour are added up again from the log and compared. One line `{ "at", "check": "history-hour", "case": "<hour in UTC>", "ok" }` goes to `results.jsonl` (the writer in `src/results.mjs`). The first run writes a line for each full hour the log holds, including hours with no act; the hour the log starts in is partial and gets no line. `history.jsonl` is separate: it holds only how many items each rule looked at.

### How much it helped

`GET /v1/help` and the "How much it helped" panel of the window give the numbers an owner can repeat, each opening the words that say how it is worked out (`src/help.mjs`, read from the engine log like `report --since`): space won and per day; when the disk would have been full without it (the free space at each reading less all that was cleared since the start of the period; it assumes the leftovers would have stayed, and the line is followed to zero when it has not reached it, marked "about"); memory won; how long the Mac was hot (memory and CPU spells joined); and the share each company and source made of the space won. A number the log does not hold shows as not measured, never 0. The panel makes no claim about agents or tokens: the logs cannot show them, because the number of agents changes for many other reasons, and that needs a trial with Swarm Janitor on and off.

`node scripts/help-check.mjs` works the same five numbers out again from the raw log with sums of its own, compares them with what the panel gets, and adds one line for each to `results.jsonl` (append only, through `src/results.mjs`): `{ "at", "check": "help", "case": "space|disk-full-date|memory|hot-time|maker-share", "ok" }`. A number that is empty is false.
