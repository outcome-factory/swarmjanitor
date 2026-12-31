// The outside check (src/outside-check.mjs): the Node, Rust and outside value of nine scorecard numbers, on a recorded Rust log
// and an invented machine (the probes are given, so no program or folder of the test machine is read).
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { scratchDir } from "./_lib/scratch-dir.mjs";
import { outsideCheck, outsideReason, seconds } from "../src/outside-check.mjs";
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
	usage: () => ({ rssMb: 42, cpuSec: 360, upSec: 3600 }),
	enginePid: () => 7,
};

test("outside check: each number has a node, rust and outside value, and a reason", async () => {
	const dir = setup();
	const r = await outsideCheck({ dir, now: NOW, probes, write: false });
	const by = Object.fromEntries(r.lines.map((l) => [l.case, l]));
	assert.equal(r.lines.length, 9);
	assert.equal(by["programs-stopped"].outside, 2);
	assert.equal(by["programs-stopped"].rust, 3);
	assert.equal(by["programs-stopped"].ok, false);
	// Program 11 is ended again as 12 under the same rule and name (a return by the rule); 13 runs again by id.
	assert.equal(by["right"].outside, 2);
	assert.equal(by["wrong"].outside, 3);
	assert.equal(by["disk-freed"].outside, 1000);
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
	assert.equal(lines.length, 9);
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
	assert.equal(by["memory-used"].rust, 44);
	assert.equal(by["memory-used"].ok, true);
	assert.equal(by["processor-used"].ok, true);
	assert.equal(by["programs-stopped"].ok, false);
});
