// The "space-view" check: a view that agrees, one that does not, and one with too much unknown.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { resultsFile } from "../src/results.mjs";
import { spaceCheck, spaceHour, spaceReadings } from "../src/space-check.mjs";

const zero = () => ({ clearable: 0, backstop: 0, never: 0, kept: 0 });
const row = (agent, session, kind, path, bytes) => ({ agent, session, kind, counts: { ...zero(), kept: 1 }, sized: { ...zero(), kept: 1 }, bytes: { ...zero(), kept: bytes }, clearable: [], backstop: [], never: [], kept: [path] });
const sizes = { "/a/one": 600, "/a/two": 400 };
const measure = (p) => sizes[p] ?? null;

test("a view that agrees with the separate measure and knows its owners is ok", () => {
	const status = { rows: [row("desktop", "s1", "worktrees", "/a/one", 600), row("board", "s2", "scratch", "/a/two", 400)] };
	for (const r of spaceReadings(status, { measure })) assert.deepEqual([r.ok, r.unknownPct], [true, 0]);
});

test("a view whose total is more than 5 percent off the separate measure is not ok", () => {
	const status = { rows: [row("desktop", "s1", "worktrees", "/a/one", 600), row("board", "s2", "scratch", "/a/two", 300)] };
	for (const r of spaceReadings(status, { measure })) assert.equal(r.ok, false);
});

test("a view with more than 10 percent unknown is not ok, and only the unknown case shows it", () => {
	const status = { rows: [row(null, "s1", "worktrees", "/a/one", 600), row("board", null, "scratch", "/a/two", 400)] };
	const [agent, session, kind] = spaceReadings(status, { measure });
	assert.deepEqual([agent.ok, agent.unknownPct], [false, 60]);
	assert.deepEqual([session.ok, session.unknownPct], [false, 40]);
	assert.deepEqual([kind.ok, kind.unknownPct], [true, 0]);
});

test("a folder inside another listed folder is measured once, and an unreadable one fails the view", () => {
	const status = { rows: [row("a", "s", "k", "/a/one", 600), row("a", "s2", "k", "/a/one/inner", 0)] };
	assert.equal(spaceReadings(status, { measure: (p) => (p === "/a/one" ? 600 : 999) })[0].ok, true);
	assert.equal(spaceReadings(status, { measure: () => null })[0].ok, false);
});

test("spaceCheck adds one line for each view with the fields of the ticket and no path", () => {
	const dir = mkdtempSync(join(tmpdir(), "sj-space-"));
	spaceCheck({ dir, measure }); // no status file: a line still, and not ok
	const lines = readFileSync(resultsFile(dir), "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l));
	assert.deepEqual(lines.map((l) => l.case), ["agent", "session", "kind"]);
	for (const l of lines) assert.deepEqual(Object.keys(l).sort(), ["at", "case", "check", "ok", "unknownPct"]);
	assert.equal(lines[0].check, "space-view");
	assert.equal(lines[0].ok, false);
});

test("the hourly run writes the 3 lines, then skips inside the hour and runs again after it", () => {
	const dir = mkdtempSync(join(tmpdir(), "space-hour-"));
	const t0 = Date.parse("2026-12-28T10:00:00Z");
	const count = () => readFileSync(resultsFile(dir), "utf8").split("\n").filter(Boolean).length;
	assert.equal(spaceHour({ dir, now: t0, measure }).length, 3);
	assert.equal(count(), 3);
	assert.equal(spaceHour({ dir, now: t0 + 59 * 60_000, measure }), null);
	assert.equal(count(), 3);
	assert.equal(spaceHour({ dir, now: t0 + 61 * 60_000, measure }).length, 3);
	assert.equal(count(), 6);
});
