# The Mac app's window and the API

The [README](../README.md) shows the menu bar window. This page is the reference for its Scorecard section and for the contract the window and any dashboard read.

## The scorecard in the app

The menu bar window of the Mac app has a Scorecard section. A picker sets the period (last 6 hours, day, week or month). Rows show what was right, wrong and missed, the disk, memory and CPU freed, the engine's own memory and CPU, and the times it stepped in. A graph below them draws each hot spell, memory and CPU apart. A number the engine does not record yet reads "Not measured yet", and with the engine off the section says so. The app reads it from `/v1/scorecard`.

## The API for the dashboard

The engine answers a dashboard through one written contract, [api/openapi.json](api/openapi.json) (OpenAPI 3.1, version
1.4.0, an example answer for each read and each action). It is JSON over HTTP on `api.sock` in `~/.swarmjanitor`, mode 0600, so only this user can
open it; there is no network port. Reads (`GET`): `/v1/state` (hot or cool, disk, memory, the engine's own load),
`/v1/space` (folders by agent, session or kind), `/v1/items` (the folders of one group, each with its reason), `/v1/history` (by hour
or by maker), `/v1/totals` (the help so far today), `/v1/scorecard` (every number of the proof for 6 hours, a day, a week and a month, worked out as `report --since` works it out from `engine.log`, and the hot times as points; a number the engine does not record yet is null, never zero), `/v1/plan` (what a run would do now: how many things, how much space, in plain
kinds, and the time of the walk it comes from) and `/v1/counts` (agents that run, agents that stopped and are not cleared yet, and
things cleared and times it stepped in over the last hour, day and week). Lists take `limit` and `after`; every answer holds a `cursor`, and `since=<cursor>`
answers `{ "changed": false }` while nothing changed. Answers come from what the engine keeps (its state, `status.json`, `report.json`,
`history.jsonl`): a read starts no walk. The one action is `POST /v1/run`: it starts one normal pass now, with the judge, the rules and every check of any
other pass. While a pass runs it starts nothing and answers 409 `running`, so two starts at once make one pass; while the Mac is hot it
answers 202 `waits` and the pass starts when the Mac is cool. The files stay as they are for their readers. `swarmjanitor api-standin [<socket>]` serves the
examples with no engine. `test/_lib/openapi.mjs` holds the contract tests, which run against any engine on a socket: a field added to an
answer passes them, a field removed or renamed fails them.
