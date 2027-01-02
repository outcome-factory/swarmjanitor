// The outside check (src/outside-check.mjs): the Node, Rust and outside value of nine scorecard numbers, on a recorded Rust log
// and an invented machine (the probes are given, so no program or folder of the test machine is read).
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { existsSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { scratchDir } from "./_lib/scratch-dir.mjs";
import { leftAloneGb, outsideCheck, BAND, outsideReason, seconds } from "../src/outside-check.mjs";
import { readResults } from "../src/results.mjs";

const NOW = Date.UTC(2026, 11, 24, 12, 0, 0);
const HOUR = 3_600_000;
const iso = (ms) => new Date(ms).toISOString();
const act = (h, a) => ({ at: iso(NOW - h * HOUR), act: { done: true, ...a } });

function setup() {
	const dir = scratchDir("outside-check");
	const rust = [
		{ at: iso(NOW - 40 * 24 * HOUR), engine: "rust", event: "events" },
		act(2, { act: "end", subject: "process", rule: "orphan", target: "11 (alpha)", freedMb: 100 }),
		act(2, { act: "end", subject: "process", rule: "orphan", target: "12 (alpha)", freedMb: 50 }),
		act(2, { act: "end", subject: "process", rule: "orphan", target: "13 (beta)", freedMb: 10 }),
		act(1, { act: "remove", subject: "folder", rule: "temp", target: "/t/gone", freedBytes: 1000 }),
		act(1, { act: "remove", subject: "folder", rule: "temp", target: "/t/again", freedBytes: 500 }),
	];
	writeFileSync(join(dir, "rust.log"), `${rust.map((l) => JSON.stringify(l)).join("\n")}\n`);
	writeFileSync(join(dir, "engine.log"), `${JSON.stringify({ at: iso(NOW - 40 * 24 * HOUR), start: true })}\n`);
	return dir;
}

// Program 13 runs again under its own name; folder /t/again is there again.
const probes = {
	pathExists: (p) => p === "/t/again",
	programs: () => new Map([[13, "beta"], [99, "other"]]),
	usage: () => ({ rssMb: 90, footprintMb: 42, cpuSec: 3000, upSec: 3600, windowCpuSec: 6, windowSec: 60 }),
	enginePid: () => 7,
};

test("outside check: each number has a node, rust and outside value, and a reason", async () => {
	const dir = setup();
	const r = await outsideCheck({ dir, now: NOW, probes, write: false });
	const by = Object.fromEntries(r.lines.map((l) => [l.case, l]));
	assert.equal(r.lines.length, 11);
	assert.equal(by["programs-stopped"].outside, 2);
	assert.equal(by["programs-stopped"].rust, 3);
	assert.equal(by["programs-stopped"].ok, false);
	// Program 11 is ended again as 12 under the same rule and name (a return by the rule); 13 runs again by id.
	// Folder /t/again is on disk, but the engine did not remove it again: a tool made it again, so it stays right.
	assert.equal(by["right"].outside, 3);
	assert.equal(by["wrong"].outside, 2);
	assert.equal(by["disk-freed"].outside, 1500);
	assert.equal(by["memory-cleared"].outside, 50);
	assert.equal(by["memory-used"].outside, 42);
	assert.equal(by["processor-used"].outside, 10);
	assert.equal(by["memory-used"].reason, "rust empty");
	assert.equal(by["left-alone"].reason, "both empty");
	assert.equal(by["missed"].outside, null);
});

test("outside check: a line the Rust value agrees with is true and says same", async () => {
	const dir = setup();
	const r = await outsideCheck({ dir, now: NOW, probes: { ...probes, pathExists: () => false, programs: () => new Map() }, write: false });
	const by = Object.fromEntries(r.lines.map((l) => [l.case, l]));
	assert.deepEqual([by["programs-stopped"].ok, by["programs-stopped"].reason], [true, "same"]);
	assert.equal(by["disk-freed"].outside, 1500);
});

test("outside check: the lines go to results.jsonl as check outside, engine rust", async () => {
	const dir = setup();
	await outsideCheck({ dir, now: NOW, probes });
	const lines = readResults(dir).filter((l) => l.check === "outside");
	assert.equal(lines.length, 11);
	assert.ok(lines.every((l) => l.engine === "rust" && typeof l.ok === "boolean" && typeof l.reason === "string"));
});

test("outside check: --hours accepts only the scorecard windows", async () => {
	await assert.rejects(() => outsideCheck({ dir: setup(), hours: 5, now: NOW, probes, write: false }), /--hours/);
});

test("outside check: the ps times and the reasons read as written", () => {
	assert.equal(seconds("96:25.09"), 5785.09);
	assert.equal(seconds("10:16:19"), 36979);
	assert.equal(seconds("1-02:00:00"), 93600);
	assert.equal(seconds("junk"), null);
	assert.equal(outsideReason(1, 2, 3, false), "differ rust=1 outside=2 node=3");
	assert.equal(outsideReason(1, null, 3, false), "outside empty");
});

test("outside check: memory and processor agree within a band of a moving reading, a count does not", async () => {
	const dir = setup();
	const self = (m, peak, cpu) => JSON.stringify({ at: iso(NOW - m * 60_000), engine: "rust", self: { rssMb: peak - 1, peakMb: peak, cpuPct: cpu } });
	writeFileSync(join(dir, "rust.log"), `${[self(30, 44, 9.5), self(20, 44, 10.1)].join("\n")}\n`, { flag: "a" });
	const r = await outsideCheck({ dir, now: NOW, probes, write: false });
	const by = Object.fromEntries(r.lines.map((l) => [l.case, l]));
	assert.equal(by["memory-used"].rust, 43);
	assert.equal(by["memory-used"].ok, true);
	assert.equal(by["processor-used"].ok, true);
	assert.equal(by["programs-stopped"].ok, false);
});

const ALL = ["right", "wrong", "missed", "left-alone", "disk-freed", "memory-used", "processor-used", "memory-cleared", "programs-stopped", "processor-recovered", "hot-times"];

/** A log, a walk and an invented machine that give a value on both sides of every one of the 11 numbers. */
function fullSetup() {
	const dir = scratchDir("outside-check-all");
	const lines = [
		{ at: iso(NOW - 40 * 24 * HOUR), engine: "rust", event: "events" },
		act(2, { act: "end", subject: "process", rule: "orphan", target: "11 (alpha)", freedMb: 100, freedCpuPct: 12.5 }),
		act(1, { act: "remove", subject: "folder", rule: "temp", target: "/t/gone", freedBytes: 1000 }),
		{ at: iso(NOW - 3 * HOUR), memorySpell: { start: iso(NOW - 3 * HOUR), end: iso(NOW - 3 * HOUR + 60_000) } },
		{ at: iso(NOW - 3 * HOUR), memorySpell: { start: iso(NOW - 3 * HOUR + 1000), end: iso(NOW - 3 * HOUR + 60_500) } },
		{ at: iso(NOW - 2 * HOUR), cpuSpell: { start: iso(NOW - 2 * HOUR), end: iso(NOW - 2 * HOUR + 60_000) } },
		{ at: iso(NOW - 30 * 60_000), engine: "rust", self: { rssMb: 41, peakMb: 42, cpuPct: 10 } },
	];
	writeFileSync(join(dir, "rust.log"), `${lines.map((l) => JSON.stringify(l)).join("\n")}\n`);
	writeFileSync(join(dir, "engine.log"), `${JSON.stringify({ at: iso(NOW - 40 * 24 * HOUR), start: true })}\n`);
	const row = { agent: "a", session: "s", kind: "k", counts: { clearable: 100, kept: 2, never: 0, backstop: 0 }, bytes: { kept: 3e9 }, sized: { kept: 2 }, clearable: ["/c/1", "/c/2", "/c/3", "/c/4"], kept: ["/k/1", "/k/2"] };
	writeFileSync(join(dir, "status.json"), JSON.stringify({ at: iso(NOW - 10 * 60_000), rows: [row] }));
	return dir;
}
const machine = {
	pathExists: (p) => p !== "/t/gone",
	programs: () => new Map(),
	usage: () => ({ rssMb: 90, footprintMb: 42, cpuSec: 3000, upSec: 3600, windowCpuSec: 6, windowSec: 60 }),
	enginePid: () => 7,
	sizeKb: (paths) => new Map(paths.map((p) => [p, p === "/k/1" ? 2_000_000 : 1_000_000])),
};

test("outside check: all 11 numbers have a value on both sides and agree", async () => {
	const dir = fullSetup();
	const r = await outsideCheck({ dir, now: NOW, probes: machine, write: false });
	assert.deepEqual(r.lines.map((l) => l.case), ALL);
	const by = Object.fromEntries(r.lines.map((l) => [l.case, l]));
	for (const c of ALL) assert.ok(by[c].rust !== null && by[c].outside !== null, `${c}: ${JSON.stringify(by[c])}`);
	// The 4 listed folders are all there, so the walk's whole count of 100 stands.
	assert.equal(by.missed.outside, 100);
	assert.equal(by.missed.rust, 100);
	assert.equal(by["left-alone"].outside, 3.07);
	assert.equal(by["processor-recovered"].outside, 12.5);
	assert.equal(by["hot-times"].outside, 2);
	assert.equal(by["hot-times"].rust, 2);
	assert.equal(by["memory-used"].ok, true);
	assert.equal(by["processor-recovered"].ok, true);
	assert.equal(by["hot-times"].ok, true);
});

test("outside check: missed scales the listed folders still on disk to the walk's count", async () => {
	const dir = fullSetup();
	const r = await outsideCheck({ dir, now: NOW, probes: { ...machine, pathExists: (p) => !["/t/gone", "/c/1", "/c/2"].includes(p) }, write: false });
	const by = Object.fromEntries(r.lines.map((l) => [l.case, l]));
	assert.equal(by.missed.outside, 50);
	assert.equal(by.missed.ok, false);
});

test("outside check: left-alone is sized in batches over several runs: empty with no size, an estimate with some, measured with all", () => {
	const dir = scratchDir("outside-du");
	const many = Array.from({ length: 29 }, (_, i) => `/k/${String(i).padStart(2, "0")}`);
	const rows = [{ kept: many, never: ["/k/00/in", "/n/1"] }];
	const asked = [];
	const probes = { pathExists: () => true, sizeKb: (paths) => (asked.push(paths), new Map(paths.map((p) => [p, 1_000_000]))) };
	// A budget of 0 sizes nothing; a clock that runs past the budget after one batch of 25 stops there.
	assert.equal(leftAloneGb({ dir, rows, probes, budgetMs: 0 }), null);
	assert.equal(asked.length, 0);
	// The clock reads 0 at the start and at the first batch, then 20 (over the budget of 10).
	const clock = [0, 0, 20];
	const first = leftAloneGb({ dir, rows, probes, budgetMs: 10, now: () => clock.shift() ?? 20 });
	// 25 of 30 sized at 1 GB each (1e6 kb): an estimate of the mean times the 30 folders, the same as the measured sum here.
	assert.equal(first, 30.72);
	assert.equal(asked.length, 1);
	// The nested /k/00/in is inside /k/00 and left out; the first batch holds 25 of the 30 folders.
	assert.equal(asked[0].length, 25);
	assert.ok(!asked[0].includes("/k/00/in"));
	assert.equal(existsSync(join(dir, "outside-du.json")), true);
	assert.equal(leftAloneGb({ dir, rows, probes }), 30.72);
	assert.equal(asked.length, 2, "the next run sizes only the 5 left");
	assert.equal(asked[1].length, 5);
});

test("outside check: memory-used is the footprint and processor-used the window share, not the resident size or lifetime mean", async () => {
	const dir = setup();
	const odd = { ...probes, usage: () => ({ rssMb: 300, footprintMb: 55, cpuSec: 3600, upSec: 3600, windowCpuSec: 3, windowSec: 60 }) };
	const r = await outsideCheck({ dir, now: NOW, probes: odd, write: false });
	assert.equal(r.outside["memory-used"], 55);
	assert.equal(r.outside["processor-used"], 5);
});

test("outside check: a peak in the window moves neither side of memory-used or processor-used", async () => {
	const dir = setup();
	const self = (m, mb, peak, cpu) => JSON.stringify({ at: iso(NOW - m * 60_000), engine: "rust", self: { rssMb: mb, peakMb: peak, cpuPct: cpu } });
	const lines = [self(50, 40, 131, 5), self(40, 41, 131, 5.2), self(30, 42, 131, 79), self(20, 41, 131, 4.8), self(10, 40, 131, 5)];
	writeFileSync(join(dir, "rust.log"), `${lines.join("\n")}\n`, { flag: "a" });
	// The machine now reads far from the lines: the lines in the window stand, not one reading.
	const r = await outsideCheck({ dir, now: NOW, probes: { ...probes, usage: () => ({ rssMb: 300, footprintMb: 96, cpuSec: 1, upSec: 1, windowCpuSec: 30, windowSec: 60 }) }, write: false });
	const by = Object.fromEntries(r.lines.map((l) => [l.case, l]));
	assert.equal(by["memory-used"].rust, 41);
	assert.equal(by["memory-used"].outside, 41);
	assert.equal(by["memory-used"].ok, true);
	assert.equal(by["processor-used"].rust, 5);
	assert.equal(by["processor-used"].outside, 5);
	assert.equal(by["processor-used"].ok, true);
});

test("outside check: missed is 0 on both sides when the walk found nothing clearable", async () => {
	const dir = fullSetup();
	const row = { agent: "a", session: "s", kind: "k", counts: { clearable: 0, kept: 2, never: 0, backstop: 0 }, bytes: { kept: 3e9 }, sized: { kept: 2 }, clearable: [], kept: ["/k/1", "/k/2"] };
	writeFileSync(join(dir, "status.json"), JSON.stringify({ at: iso(NOW - 10 * 60_000), rows: [row] }));
	const r = await outsideCheck({ dir, now: NOW, probes: machine, write: false });
	const by = Object.fromEntries(r.lines.map((l) => [l.case, l]));
	assert.equal(by.missed.outside, 0);
	assert.equal(by.missed.rust, 0);
	assert.equal(by.missed.ok, true);
});

test("outside check: left-alone agrees when the walk lists fewer folders than it counts", async () => {
	const dir = fullSetup();
	const row = { agent: "a", session: "s", kind: "k", counts: { clearable: 0, kept: 50, never: 0, backstop: 0 }, bytes: { kept: 3e9 }, sized: { kept: 2 }, clearable: [], kept: ["/k/1", "/k/2"] };
	writeFileSync(join(dir, "status.json"), JSON.stringify({ at: iso(NOW - 10 * 60_000), rows: [row] }));
	const r = await outsideCheck({ dir, now: NOW, probes: machine, write: false });
	const by = Object.fromEntries(r.lines.map((l) => [l.case, l]));
	assert.equal(by["left-alone"].rust, 3);
	assert.equal(by["left-alone"].outside, 3.07);
	assert.equal(by["left-alone"].ok, true);
});

test("outside check: a walk and a du that sized only part of the folders both give an estimate, within BAND", async () => {
	const dir = fullSetup();
	// 30 left-alone folders listed; the walk sized 20 (40 GB, 2 GB each) and du sizes 25 (1 GB each in the probe).
	const kept = Array.from({ length: 30 }, (_, i) => `/k/${String(i).padStart(2, "0")}`);
	const row = { agent: "a", session: "s", kind: "k", counts: { clearable: 0, kept: 30, never: 0, backstop: 0 }, bytes: { kept: 20e9 }, sized: { kept: 20 }, clearable: [], kept };
	writeFileSync(join(dir, "status.json"), JSON.stringify({ at: iso(NOW - 10 * 60_000), rows: [row] }));
	// du cannot read the last 5 folders, so they stay unsized.
	const probes = { ...machine, sizeKb: (paths) => new Map(paths.filter((p) => p < "/k/25").map((p) => [p, 1_000_000])) };
	const r = await outsideCheck({ dir, now: NOW, probes, write: false });
	const by = Object.fromEntries(r.lines.map((l) => [l.case, l]));
	assert.equal(by["left-alone"].rust, 30);
	assert.ok(by["left-alone"].outside > 0);
	assert.equal(by["left-alone"].ok, true);
});
