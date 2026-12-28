# Swarm Janitor audit on a Mac: menu bar window, dashboard, live CLI

Run on a Mac with the live engine's data (read only). The two windows were drawn offscreen from the real app views and the live socket; no window opened and nothing was written to the engine. Pictures: shots/popover.png (menu bar window, 320 pt wide, 2015 pt tall), shots/dashboard.png (dashboard, top 1500 pt).

## Menu bar window
- Height 2015 pt: covered by OSS-9058 (limit the lists, window under 700 pt).
- Period bars all read 3.9 GB for 6 hours, day, week and month: covered by OSS-6561.
- "unknown" owns 18.4 GB of the disk split: covered by OSS-7128.
- Not covered: folder names print raw ("-Users-...-worktrees-<id>") and both name and reason are cut with "..." (NEW 1).
- Not covered: the same number 22386 shows as Cleared, Right and Times it stepped in; "0 bytes" beside "0 MB"; "not measured" beside "Not measured yet"; "Times the Mac went hot: 0" is left aligned in a table of right aligned values; an empty pill sits under Temporary files; "Disk would have been full" prints a UTC time (NEW 2).

## Dashboard
- Both chart axes print scientific notation (1.5E10, 5.0E9, 1.0E11) beside byte totals in GB (NEW 3).
- Counts read "1 items"; zero sizes read "Zero KB" (NEW 4).
- npm and Outcome Factory share one blue in the legend and bars (NEW 5).

## CLI (each command run on the Mac, bin/swarmjanitor.mjs)
| Command | Result |
|---|---|
| (none), --version, help | version 0.0.0, command list, exit 0 |
| metrics, metrics maybe | status line; bad word exits 64 |
| report | exits 64 with a clear line |
| report --since .. --to .. | engine part says no history for the window, then prints a second "Before" block for a different 7 days |
| report --before 2026-12-27 and --before 2026-12-20 | both print the same window (7 days ending now): the date is ignored (NEW 6) |
| stats --days 2 / x | lines up to 159 characters; "a separate total: 1714416" processes; x exits 64 |
| explain / explain 1 | usage error exit 64; sentence block, exit 0 |
| preview | 15 acts, lines up to 246 characters with full paths |
| services, services --json | one sentence; {"acted":false} |
| engine, engine bogus | prints bare "node"; bad word exits 64 |
| session-end (no --pid) | exits 0 with no output and records the parent process as the ended session on the live engine (NEW 7) |
| session-end --pid 0, bogus | exit 64 with a clear line |
| load-check | "loaded" |
Not run live (they change the Mac): run, setup, retire, update, resume, metrics on/off, engine node|rust, services restore, api-standin.
