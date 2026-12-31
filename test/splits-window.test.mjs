// The split check compares only the hours that every log with acts still holds, and the kept hours of a day that two
// engines wrote equal the logs: one act in the kept act file and in a log counts once, though the two stamp it a few ms apart.
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { addAct, checkHours, checkSplits, readTotals, storeHours } from "../src/totals.mjs";

const maker = { app: "Editor", company: "Acme", type: "build-cache", source: "tmp", agent: "desktop", session: "s1" };
const act = (at, rule, freedBytes) => ({ at, act: { act: "remove", target: `/tmp/${rule}`, rule, maker, done: true, freedBytes } });
const text = (lines) => `${lines.map((l) => JSON.stringify(l)).join("\n")}\n`;

test("an older log whose lines start days before its first act does not stretch the window back", () => {
	const dir = mkdtempSync(join(tmpdir(), "sj-win-"));
	const now = Date.parse("2026-12-22T12:30:00Z");
	// The Node log holds acts from the 21st, the light log starts on the 20th but acts only from the 22nd.
	const node = [act("2026-12-21T08:10:00.000Z", "r0", 5), act("2026-12-21T10:10:00.000Z", "r0", 7), act("2026-12-22T07:10:00.000Z", "r1", 9)];
	const light = [{ at: "2026-12-20T00:00:00.000Z", start: 1 }, act("2026-12-22T07:20:00.000Z", "r2", 11), act("2026-12-22T09:20:00.000Z", "r2", 13)];
	writeFileSync(join(dir, "engine.log"), text(node));
	writeFileSync(join(dir, "rust.log"), text(light));
	// The kept hours hold the acts of the 21st, which the light log never saw.
	const kept = new Map();
	for (const l of node) addAct(kept, Date.parse(l.at), l.act);
	for (const l of light.filter((x) => x.act)) addAct(kept, Date.parse(l.at), l.act);
	// And hours before any act of either log, which no log can match.
	addAct(kept, Date.parse("2026-12-20T10:10:00.000Z"), act("", "r9", 3).act);
	storeHours(dir, kept);
	const written = checkSplits(dir, { now });
	assert.equal(written.length, 7);
	assert.ok(written.every((l) => l.ok === true), JSON.stringify(written));
});

test("a failing split line names the sum of its parts and the log total", () => {
	const dir = mkdtempSync(join(tmpdir(), "sj-win-"));
	const now = Date.parse("2026-12-22T12:30:00Z");
	writeFileSync(join(dir, "engine.log"), text([act("2026-12-22T01:10:00.000Z", "r0", 5), act("2026-12-22T03:10:00.000Z", "r0", 7)]));
	const kept = new Map();
	addAct(kept, Date.parse("2026-12-22T03:10:00.000Z"), act("", "r0", 8).act);
	storeHours(dir, kept);
	const line = checkSplits(dir, { now }).find((l) => l.case === "rule");
	assert.equal(line.ok, false);
	assert.deepEqual(line.sum, [1, 8, 0]);
	assert.deepEqual(line.log, [1, 7, 0]);
});

test("an act in the kept act file and in a log, stamped a few ms apart, counts once in the kept hour", () => {
	const dir = mkdtempSync(join(tmpdir(), "sj-win-"));
	const now = Date.parse("2026-12-22T12:30:00Z");
	const a = act("2026-12-22T05:10:00.100Z", "r0", 5);
	const b = act("2026-12-22T05:10:00.104Z", "r0", 5);
	writeFileSync(join(dir, "acts.jsonl"), text([{ at: a.at, act: a.act }]));
	writeFileSync(join(dir, "acts-start.json"), JSON.stringify({ at: Date.parse("2026-12-22T00:00:00Z") }));
	writeFileSync(join(dir, "engine.log"), text([b]));
	checkHours(dir, { now });
	const hour = readTotals(dir, { days: 2, now }).hours.find((h) => h.hour === "2026-12-22T05");
	assert.equal(hour.count, 1);
	assert.equal(hour.bytes, 5);
});
