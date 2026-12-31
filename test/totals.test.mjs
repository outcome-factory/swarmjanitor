import assert from "node:assert/strict";
import { mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { addAct, checkHours, createTotals, hourOf, readTotals, storeHours, totalsDir } from "../src/totals.mjs";

const T0 = Date.parse("2026-12-20T00:00:00Z");
const HOUR = 3_600_000;
const tmp = () => mkdtempSync(join(tmpdir(), "sj-totals-"));
// A small made-up random source, so each run holds the same data.
const rng = (seed) => () => ((seed = (seed * 1664525 + 1013904223) >>> 0) / 2 ** 32);

const APPS = ["Alpha", "Beta", "Gamma", "Delta", "Epsilon", "Zeta", "Eta", "Theta", "Iota", "Kappa", "Lambda", "Mu"];
const RULES = ["test-folders", "session-scratch", "package-cache", "browser-copy", "idle-server", "work-folder", "dead-run", "heat"];

/** One made-up act record for the hour `n`; `r` is the random source. */
function record(r, n, sessions = 8) {
	const done = r() > 0.01;
	const a = Math.floor(r() * APPS.length);
	const app = APPS[a];
	const folder = r() > 0.2;
	const session = Math.floor(r() * sessions);
	// An app is made by one company, has one source and mostly one rule, as the real log shows: about 100 combinations an hour.
	return {
		act: folder ? "remove" : "end",
		subject: folder ? "folder" : "process",
		target: folder ? `/work/${app}/run-${Math.floor(r() * 1e6)}` : `${Math.floor(r() * 90000)} (${app} helper)`,
		rule: RULES[a % RULES.length],
		why: "made up",
		maker: { app, company: `${app} Co`, type: folder ? "test folder" : "process", source: `host/team/repo-${a}`, agent: session % 2 ? "agent-one" : "unknown", session: `session-${n % 24}-${session}` },
		done,
		...(done ? (folder ? { freedBytes: Math.floor(r() * 5e8) } : { freedMb: Math.floor(r() * 900) }) : { refused: "gone" }),
	};
}

const logLine = (at, rec) => JSON.stringify({ at: new Date(at).toISOString(), act: rec });

/** Sums the records the plain way, without the module: the answer the totals must equal. */
function plainSum(lines) {
	const s = { count: 0, bytes: 0, mb: 0, kept: 0 };
	for (const { act } of lines) {
		if (act.done) {
			s.count += 1;
			s.bytes += act.freedBytes ?? 0;
			s.mb += act.freedMb ?? 0;
		} else s.kept += 1;
	}
	return s;
}

test("a log filled once gives the same totals as the log, and each full hour gets a line", () => {
	const dir = tmp();
	const r = rng(7);
	const lines = [];
	// Hours 5 to 12 of the day; the log starts in the middle of hour 5, and hour 9 holds no act at all.
	for (let h = 5; h <= 12; h++) {
		if (h === 9) continue;
		for (let i = 0; i < 40; i++) lines.push({ at: new Date(T0 + h * HOUR + (h === 5 ? 1_800_000 : 0) + i * 60_000).toISOString(), act: record(r, h) });
	}
	writeFileSync(join(dir, "engine.log"), `${JSON.stringify({ at: new Date(T0 + 5 * HOUR + 1_800_000).toISOString(), start: 1 })}\n${lines.map((l) => JSON.stringify(l)).join("\n")}\n`);
	const now = T0 + 12 * HOUR + 30 * 60_000;
	const written = checkHours(dir, { now });
	// Hour 5 is partial (not checked), hours 6 to 11 are full; hour 12 is still running.
	assert.deepEqual(written.map((w) => w.case), ["6", "7", "8", "9", "10", "11"].map((h) => `2026-12-20T${h.padStart(2, "0")}`));
	assert.ok(written.every((w) => w.ok === true && w.check === "history-hour"));
	const results = readFileSync(join(dir, "results.jsonl"), "utf8").trim().split("\n").map((l) => JSON.parse(l));
	assert.equal(results.length, 6);
	assert.deepEqual(Object.keys(results[0]).sort(), ["at", "case", "check", "light", "ok"]);
	const got = readTotals(dir, { days: 3, now });
	assert.deepEqual(got.total, plainSum(lines));
	// The total of each hour equals the plain sum of that hour's lines.
	for (const hs of got.hours) assert.deepEqual({ count: hs.count, bytes: hs.bytes, mb: hs.mb, kept: hs.kept }, plainSum(lines.filter((l) => hourOf(Date.parse(l.at)) === hs.hour)));
	// A second run writes nothing again.
	assert.deepEqual(checkHours(dir, { now }), []);
	// The next hour is checked when it ends.
	assert.deepEqual(checkHours(dir, { now: now + HOUR }).map((w) => w.case), ["2026-12-20T12"]);
	rmSync(dir, { recursive: true });
});

test("a live hour that differs from the log is written with ok false, then rewritten from the log with ok true", () => {
	const dir = tmp();
	const r = rng(3);
	const lines = [];
	for (let i = 0; i < 20; i++) lines.push({ at: new Date(T0 + HOUR + i * 60_000).toISOString(), act: record(r, 1) });
	lines.push({ at: new Date(T0 + 3 * HOUR).toISOString(), act: record(r, 3) });
	writeFileSync(join(dir, "engine.log"), `${JSON.stringify({ at: new Date(T0).toISOString(), start: 1 })}\n${lines.map((l) => JSON.stringify(l)).join("\n")}\n`);
	let clock = T0 + HOUR;
	const totals = createTotals({ dir, now: () => clock });
	// The live part sees every act of hour 1 but one.
	for (const l of lines.slice(0, 19)) {
		clock = Date.parse(l.at);
		totals.add(l.act, clock);
	}
	const written = checkHours(dir, { now: T0 + 2 * HOUR + 60_000, totals });
	assert.deepEqual(written, [{ check: "history-hour", case: "2026-12-20T01", ok: false, light: 0 }, { check: "history-hour", case: "2026-12-20T01", ok: true, light: 0 }]);
	assert.deepEqual(readTotals(dir, { days: 2, now: T0 + 2 * HOUR }).total, plainSum(lines.slice(0, 20)));
	rmSync(dir, { recursive: true });
});

test("an act logged after the last save and then a restart leaves the kept totals equal to the log", () => {
	const dir = tmp();
	const r = rng(21);
	const lines = [];
	let clock = T0 + HOUR;
	const totals = createTotals({ dir, now: () => clock });
	for (let i = 0; i < 10; i++) {
		clock = T0 + HOUR + i * 1000;
		const act = record(r, 1);
		lines.push({ at: new Date(clock).toISOString(), act });
		totals.add(act, clock);
	}
	// Quiet spell: the last acts are dirty, and the engine's tick saves them once the last save is old.
	clock += 61_000;
	totals.due();
	const stored = readTotals(dir, { days: 2, now: clock }).total;
	assert.deepEqual(stored, plainSum(lines));
	// An act just before the stop is saved by the stop.
	const last = record(r, 1);
	lines.push({ at: new Date(clock + 1).toISOString(), act: last });
	totals.add(last, clock + 1);
	totals.flush();
	writeFileSync(join(dir, "engine.log"), `${JSON.stringify({ at: new Date(T0).toISOString(), start: 1 })}\n${lines.map((l) => JSON.stringify(l)).join("\n")}\n`);
	assert.deepEqual(checkHours(dir, { now: T0 + 3 * HOUR }).map((w) => [w.case, w.ok]), [["2026-12-20T01", true], ["2026-12-20T02", true]]);
	assert.deepEqual(readTotals(dir, { days: 2, now: T0 + 3 * HOUR }).total, plainSum(lines));
	rmSync(dir, { recursive: true });
});

test("a stored hour that was checked and is wrong is rewritten from the log and then reads ok", () => {
	const dir = tmp();
	const r = rng(5);
	const lines = [];
	for (let h = 1; h <= 3; h++) for (let i = 0; i < 12; i++) lines.push({ at: new Date(T0 + h * HOUR + i * 60_000).toISOString(), act: record(r, h) });
	writeFileSync(join(dir, "engine.log"), `${JSON.stringify({ at: new Date(T0).toISOString(), start: 1 })}\n${lines.map((l) => JSON.stringify(l)).join("\n")}\n`);
	const now = T0 + 4 * HOUR;
	assert.ok(checkHours(dir, { now }).every((w) => w.ok));
	// Hour 2 is later stored wrong (an act lost at a restart).
	const wrong = new Map();
	const h2 = new Map();
	for (const l of lines.filter((x) => hourOf(Date.parse(x.at)) === "2026-12-20T02").slice(0, 11)) addAct(h2, Date.parse(l.at), l.act);
	wrong.set("2026-12-20T02", h2.get("2026-12-20T02"));
	storeHours(dir, wrong);
	assert.notDeepEqual(readTotals(dir, { days: 2, now }).total, plainSum(lines));
	assert.deepEqual(checkHours(dir, { now }), [{ check: "history-hour", case: "2026-12-20T02", ok: true, light: 0 }]);
	assert.deepEqual(readTotals(dir, { days: 2, now }).total, plainSum(lines));
	const results = readFileSync(join(dir, "results.jsonl"), "utf8").trim().split("\n").map((l) => JSON.parse(l)).filter((l) => l.case === "2026-12-20T02");
	assert.equal(results.at(-1).ok, true);
	assert.deepEqual(checkHours(dir, { now }), []);
	rmSync(dir, { recursive: true });
});

test("a restart goes on from the day file, and live adds equal the log", () => {
	const dir = tmp();
	const r = rng(11);
	const lines = [];
	let clock = T0 + 2 * HOUR;
	let totals = createTotals({ dir, now: () => clock });
	for (let i = 0; i < 30; i++) {
		clock = T0 + 2 * HOUR + i * 60_000;
		const act = record(r, 2);
		lines.push({ at: new Date(clock).toISOString(), act });
		totals.add(act, clock);
		if (i === 14) {
			totals.stop();
			totals = createTotals({ dir, now: () => clock });
		}
	}
	totals.stop();
	writeFileSync(join(dir, "engine.log"), `${JSON.stringify({ at: new Date(T0).toISOString(), start: 1 })}\n${lines.map((l) => JSON.stringify(l)).join("\n")}\n`);
	assert.deepEqual(checkHours(dir, { now: T0 + 4 * HOUR }).map((w) => [w.case, w.ok]), [["2026-12-20T01", true], ["2026-12-20T02", true], ["2026-12-20T03", true]]);
	assert.deepEqual(readTotals(dir, { days: 2, now: T0 + 4 * HOUR }).total, plainSum(lines));
	rmSync(dir, { recursive: true });
});

test("the largest items of an hour are kept, and only the largest", () => {
	const hours = new Map();
	for (let i = 1; i <= 40; i++) addAct(hours, T0 + i, { act: "remove", target: `/work/item-${i}`, rule: "r", maker: {}, done: true, freedBytes: i * 1000 });
	const dir = tmp();
	storeHours(dir, hours);
	const { big } = readTotals(dir, { days: 2, now: T0 + HOUR });
	assert.equal(big[0].bytes, 40_000);
	assert.ok(big.length <= 10);
	rmSync(dir, { recursive: true });
});

/** A year of hours at the rate of the dev Mac: its log held 85 combinations an hour over 17 hours. */
function writeYear(dir, days, perHour = 100) {
	const r = rng(99);
	for (let d = 0; d < days; d++) {
		const hours = new Map();
		for (let h = 0; h < 24; h++) {
			const at = T0 - d * 24 * HOUR + h * HOUR;
			// About 6 acts to each combination: the log held 640 acts an hour.
			for (let i = 0; i < perHour * 6; i++) addAct(hours, at + i, record(r, d * 24 + h));
		}
		storeHours(dir, hours);
	}
}

test("one year of history stays under 20 MB at the dev Mac's rate", () => {
	const dir = tmp();
	writeYear(dir, 365);
	const files = readdirSync(totalsDir(dir));
	assert.equal(files.length, 365);
	const bytes = files.reduce((n, f) => n + statSync(join(totalsDir(dir), f)).size, 0);
	assert.ok(bytes < 20 * 1024 * 1024, `${bytes} bytes`);
	rmSync(dir, { recursive: true });
});

test("a read of 30 days takes under 100 ms", () => {
	const dir = tmp();
	writeYear(dir, 31);
	const now = T0 + 23 * HOUR;
	readTotals(dir, { days: 30, now });
	const times = [];
	for (let i = 0; i < 5; i++) {
		const t = performance.now();
		const got = readTotals(dir, { days: 30, now });
		times.push(performance.now() - t);
		assert.ok(got.hours.length >= 24 * 29 && got.rows.length > 20_000);
	}
	// The best of five: a loaded machine slows one run, not all of them.
	assert.ok(Math.min(...times) < 100, `${times.map((t) => t.toFixed(0)).join(", ")} ms`);
	rmSync(dir, { recursive: true });
});

// --- the kept act file (acts.jsonl): the check does not depend on the rotating engine log ---------------------------

const readActs = (dir) => readFileSync(join(dir, "acts.jsonl"), "utf8").trim().split("\n").map((l) => JSON.parse(l));

/** The hours `from` to `to` (inclusive) of live acts: each is added to the totals as the engine does; returns the made lines. */
function liveHours(totals, r, from, to, perHour = 6, clockTo = () => {}) {
	const lines = [];
	for (let h = from; h <= to; h++) {
		for (let i = 0; i < perHour; i++) {
			const at = T0 + h * HOUR + 12_000 + i * 60_000;
			const act = record(r, h);
			lines.push({ at: new Date(at).toISOString(), act });
			clockTo(at);
			totals.add(act, at);
		}
	}
	return lines;
}

test("an engine log rotated at x:00:12 still gives a line for the hour that ended", () => {
	const dir = tmp();
	const r = rng(41);
	let clock = T0 + 15 * HOUR;
	const totals = createTotals({ dir, now: () => clock });
	// First run, with a log that began in hour 15.
	writeFileSync(join(dir, "engine.log"), `${JSON.stringify({ at: new Date(T0 + 15 * HOUR + 1000).toISOString(), start: 1 })}\n`);
	assert.deepEqual(checkHours(dir, { now: clock, totals }), []);
	const lines = liveHours(totals, r, 15, 16, 6, (t) => (clock = t));
	// The hourly job rotates the log just before the check: the log now starts at 17:00:12 and holds no act of hour 16.
	writeFileSync(join(dir, "engine.log"), `${JSON.stringify({ at: new Date(T0 + 17 * HOUR + 12_000).toISOString(), start: 1 })}\n`);
	writeFileSync(join(dir, "engine.log.1"), "");
	clock = T0 + 17 * HOUR + 12_000;
	assert.deepEqual(checkHours(dir, { now: clock, totals }).map((w) => [w.case, w.ok]), [["2026-12-20T16", true]]);
	assert.deepEqual(readTotals(dir, { days: 2, now: clock }).total, plainSum(lines));
	rmSync(dir, { recursive: true });
});

test("3 hours in a row give 3 ok lines, one for each hour, whatever the log holds", () => {
	const dir = tmp();
	const r = rng(42);
	let clock = T0 + 15 * HOUR + 5000;
	const totals = createTotals({ dir, now: () => clock });
	assert.deepEqual(checkHours(dir, { now: clock, totals }), []);
	liveHours(totals, r, 15, 18, 6, (t) => (clock = t));
	const got = [];
	for (const h of [16, 17, 18, 19]) {
		clock = T0 + h * HOUR + 12_000;
		got.push(...checkHours(dir, { now: clock, totals }));
	}
	// Hour 15 began before the file did: it is the one partial hour, never checked.
	assert.deepEqual(got.map((w) => [w.case, w.ok]), ["16", "17", "18"].map((h) => [`2026-12-20T${h}`, true]));
	assert.deepEqual(checkHours(dir, { now: clock, totals }), []);
	rmSync(dir, { recursive: true });
});

test("a wrong kept hour is written false once, repaired from the act file, then written ok", () => {
	const dir = tmp();
	const r = rng(43);
	let clock = T0 + 15 * HOUR + 5000;
	const totals = createTotals({ dir, now: () => clock });
	checkHours(dir, { now: clock, totals });
	const lines = liveHours(totals, r, 16, 17, 6, (t) => (clock = t));
	clock = T0 + 17 * HOUR + 12_000;
	// The kept hour 16 lost an act.
	const wrong = new Map();
	for (const l of lines.filter((x) => hourOf(Date.parse(x.at)) === "2026-12-20T16").slice(1)) addAct(wrong, Date.parse(l.at), l.act);
	totals.flush();
	storeHours(dir, wrong);
	assert.deepEqual(checkHours(dir, { now: clock, totals }), [{ check: "history-hour", case: "2026-12-20T16", ok: false, light: 0 }, { check: "history-hour", case: "2026-12-20T16", ok: true, light: 0 }]);
	assert.deepEqual(readTotals(dir, { days: 2, now: clock }).total, plainSum(lines));
	assert.deepEqual(checkHours(dir, { now: clock, totals }), []);
	rmSync(dir, { recursive: true });
});

test("the act file holds no path or name of a target and is pruned at 60 days", () => {
	const dir = tmp();
	const r = rng(44);
	const totals = createTotals({ dir, now: () => T0 });
	liveHours(totals, r, 1, 1);
	const text = readFileSync(join(dir, "acts.jsonl"), "utf8");
	assert.ok(!text.includes("/work/") && !text.includes("helper") && !text.includes('"target"') && !text.includes('"why"'));
	assert.equal(readActs(dir).length, 6);
	// 61 days later the lines are gone.
	checkHours(dir, { now: T0 + 61 * 24 * HOUR });
	assert.equal(readFileSync(join(dir, "acts.jsonl"), "utf8"), "");
	rmSync(dir, { recursive: true });
});

const act = (n, done = true) => ({ act: "end", subject: "process", target: `${n} (Alpha helper)`, rule: "dead-run", why: "made up", maker: { app: "Alpha", company: "Alpha Co", type: "process", source: "unknown", agent: "unknown", session: "unknown" }, done, freedMb: 10 });
const lineAt = (at, rec) => `${JSON.stringify({ at: new Date(at).toISOString(), act: rec })}\n`;
const selfAt = (at) => `${JSON.stringify({ at: new Date(at).toISOString(), self: { rssMb: 1 } })}\n`;

test("the acts of both logs count in the kept totals, an act in both counts once, and each hour line says how many are the light version's", () => {
	const dir = tmp();
	let clock = T0 + 5 * HOUR + 10_000;
	checkHours(dir, { now: clock });
	// Hour 6: two acts only in the Node log, one in both logs, three only in the Rust log. Hour 7: no line in either log.
	// Hour 8: a Rust log self line and no act.
	writeFileSync(join(dir, "engine.log"), lineAt(T0 + 6 * HOUR + 1000, act(1)) + lineAt(T0 + 6 * HOUR + 2000, act(2)) + lineAt(T0 + 6 * HOUR + 3000, act(3)));
	writeFileSync(join(dir, "rust.log"), lineAt(T0 + 6 * HOUR + 3000, act(3)) + lineAt(T0 + 6 * HOUR + 4000, act(4)) + lineAt(T0 + 6 * HOUR + 5000, act(5)) + lineAt(T0 + 6 * HOUR + 6000, act(6)) + selfAt(T0 + 8 * HOUR + 1000));
	clock = T0 + 9 * HOUR + 5000;
	const written = checkHours(dir, { now: clock });
	assert.deepEqual(written.filter((w) => w.case === "2026-12-20T06").at(-1), { check: "history-hour", case: "2026-12-20T06", ok: true, light: 4 });
	assert.deepEqual(written.find((w) => w.case === "2026-12-20T07"), { check: "history-hour", case: "2026-12-20T07", ok: true, missing: true });
	assert.deepEqual(written.find((w) => w.case === "2026-12-20T08"), { check: "history-hour", case: "2026-12-20T08", ok: true, light: 0 });
	const got = readTotals(dir, { days: 2, now: clock });
	assert.equal(got.total.count, 6);
	assert.equal(got.total.mb, 60);
	assert.equal(got.hours.find((h) => h.hour === "2026-12-20T07"), undefined);
	// The Rust log rolls away: the kept acts still hold them.
	writeFileSync(join(dir, "rust.log"), "");
	assert.deepEqual(checkHours(dir, { now: clock }), []);
	assert.equal(readTotals(dir, { days: 2, now: clock }).total.count, 6);
	rmSync(dir, { recursive: true });
});

test("500,000 acts in a log end with no stack error", () => {
	const dir = tmp();
	checkHours(dir, { now: T0 + 5 * HOUR + 10_000 });
	const one = act(1);
	const body = [];
	for (let i = 0; i < 500_000; i++) body.push(lineAt(T0 + 6 * HOUR + (i % 3_000_000), one));
	writeFileSync(join(dir, "rust.log"), body.join(""));
	const clock = T0 + 7 * HOUR + 5000;
	const written = checkHours(dir, { now: clock });
	assert.equal(written.at(-1).light, 500_000);
	assert.equal(readTotals(dir, { days: 2, now: clock }).total.count, 500_000);
	rmSync(dir, { recursive: true });
});
