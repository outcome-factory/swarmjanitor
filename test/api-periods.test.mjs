// The periods of /v1/counts and /v1/scorecard cover the whole period they name: the kept hourly history (src/totals.mjs)
// gives the hours the engine log no longer holds, and each period says how far back its data reaches.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { createApi } from "../src/api.mjs";
import { addAct, storeHours } from "../src/totals.mjs";

const NOW = Date.UTC(2026, 11, 24, 12, 0, 0);
const HOUR = 3_600_000;
const DAY = 24 * HOUR;
const iso = (ms) => new Date(ms).toISOString();
const live = () => ({ version: "1", commit: "abc", startedAt: iso(NOW - 40 * DAY), verdict: "cool", reading: {}, self: {} });
const act = (rule, bytes) => ({ act: "remove", rule, target: "/x", done: true, freedBytes: bytes });

/** A log of one day (3 acts in it) and a kept history of 10 days: one 1 GB removal at 09:00 of each of the days 2 to 9 back. */
function planted({ historyDays = 9 } = {}) {
	const dir = mkdtempSync(join(tmpdir(), "periods-"));
	const log = [
		{ at: iso(NOW - 20 * HOUR), start: true },
		{ at: iso(NOW - 2 * HOUR), act: act("worktrees", 3e9) },
		{ at: iso(NOW - 2 * HOUR), act: { act: "end", rule: "idle-tool-servers", subject: "process", target: "13 server-c", done: true, freedMb: 500 } },
		{ at: iso(NOW - 2 * HOUR), act: { act: "pause", rule: "bulk-work", done: true } },
	];
	writeFileSync(join(dir, "engine.log"), `${log.map((l) => JSON.stringify(l)).join("\n")}\n`);
	const hours = new Map();
	for (let d = 2; d <= historyDays; d++) addAct(hours, NOW - d * DAY - 3 * HOUR, act("temp", 1e9));
	// The hours the log holds are in the history too: they must not count twice.
	for (const l of log.slice(1)) addAct(hours, Date.parse(l.at), l.act);
	storeHours(dir, hours);
	return dir;
}
const api = (dir) => createApi({ dir, state: live, now: () => NOW });
const counts = (dir) => Object.fromEntries(api(dir).answer("/v1/counts").body.periods.map((p) => [p.period, p]));
const windows = (dir) => Object.fromEntries(api(dir).answer("/v1/scorecard").body.windows.map((w) => [w.window, w]));

test("periods: a week and a month hold the kept days the log no longer reaches", () => {
	const dir = planted();
	const c = counts(dir);
	// The log's 3 acts (2 cleared) plus one removal for each of the 5 kept days inside the week and 8 inside the month.
	assert.deepEqual([c.day.cleared, c.day.steppedIn], [2, 3]);
	assert.deepEqual([c.week.cleared, c.week.steppedIn], [7, 8]);
	assert.deepEqual([c.month.cleared, c.month.steppedIn], [10, 11]);
	const w = windows(dir);
	assert.equal(w["1d"].numbers.diskFreedBytes, 3e9);
	assert.equal(w["1w"].numbers.diskFreedBytes, 8e9);
	assert.equal(w["1mo"].numbers.diskFreedBytes, 11e9);
	assert.equal(w["1w"].numbers.stepIns, 8);
	assert.equal(w["1mo"].numbers.stepIns, 11);
	assert.equal(w["1w"].numbers.memoryFreedMb, 500);
});

test("periods: counts answers 6h, day, week and month and each says how far back its data reaches", () => {
	const dir = planted();
	const c = counts(dir);
	for (const k of ["6h", "day", "week", "month"]) assert.ok(c[k], k);
	assert.deepEqual([c["6h"].cleared, c["6h"].steppedIn], [2, 3]);
	// The history reaches back 9 days: the day and the week reach back their whole length, the month only as far as the history.
	assert.deepEqual([c.day.coveredHours, c.day.coveredFrom], [24, iso(NOW - DAY)]);
	assert.deepEqual([c.week.coveredHours, c.week.coveredFrom], [168, iso(NOW - 7 * DAY)]);
	assert.equal(c.month.coveredHours, 9 * 24 + 3);
	assert.equal(c.month.coveredFrom, iso(NOW - 9 * DAY - 3 * HOUR));
	const w = windows(dir);
	assert.deepEqual([w["1w"].coveredHours, w["1mo"].coveredHours, w["1d"].coveredHours], [168, 9 * 24 + 3, 24]);
	assert.equal(w["1mo"].coveredFrom, iso(NOW - 9 * DAY - 3 * HOUR));
});

test("periods: with no history the week reaches back only as far as the log, and says so", () => {
	const dir = planted({ historyDays: 1 });
	const c = counts(dir);
	assert.equal(c.week.coveredHours, 20);
	assert.deepEqual([c.week.cleared, c.week.steppedIn], [2, 3]);
	assert.equal(windows(dir)["1w"].coveredHours, 20);
	const none = mkdtempSync(join(tmpdir(), "periods-none-"));
	const nothing = counts(none);
	assert.deepEqual([nothing.week.coveredFrom, nothing.week.coveredHours], [null, 0]);
	assert.equal(windows(none)["1w"].numbers.diskFreedBytes, null);
});
