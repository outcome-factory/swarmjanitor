// The 11 scorecard numbers, each from the app and from the separate script, on a recorded log in the live line shapes
// (the shapes of test/api-scorecard.test.mjs, taken from the engine's own act, self, spell and respawn lines) and a walk status.
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { appendFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { scratchDir } from "./_lib/scratch-dir.mjs";
import { CASES, scoreCheck } from "../ops/score-check.mjs";
import { FIELD } from "../src/score-check.mjs";
import { readFileSync } from "node:fs";
import { readResults } from "../src/results.mjs";
import { scoreHour } from "../src/score-check.mjs";

const NOW = Date.UTC(2026, 11, 24, 12, 0, 0);
const HOUR = 3_600_000;
const iso = (ms) => new Date(ms).toISOString();
const act = (h, a) => ({ at: iso(NOW - h * HOUR), act: { done: true, ...a } });

function folder({ status = true, cpu = true } = {}) {
	const dir = scratchDir("score-check");
	const lines = [
		{ at: iso(NOW - 40 * 24 * HOUR), start: true },
		act(2, { act: "remove", rule: "worktrees", target: "/w/one", freedBytes: 3e9 }),
		act(2.5, { act: "remove", rule: "temp", target: "/t/back", freedBytes: 1e9 }),
		act(1.5, { act: "remove", rule: "temp", target: "/t/back", freedBytes: 1e9 }),
		act(2, { act: "end", rule: "idle-tool-servers", subject: "process", target: "13 (server-c)", freedMb: 500, ...(cpu ? { freedCpuPct: 12.5 } : {}) }),
		act(2, { act: "end", rule: "idle-tool-servers", subject: "process", target: "14 (server-d)", freedMb: 100, ...(cpu ? { freedCpuPct: 2 } : {}) }),
		{ at: iso(NOW - 1.9 * HOUR), relief: "respawning", name: "server-d" },
		act(2, { act: "pause", rule: "bulk-work" }),
		{ at: iso(NOW - 3 * HOUR), self: { rssMb: 40, peakMb: 55, cpuPct: 0.5 } },
		{ at: iso(NOW - 3 * HOUR + 60_000), self: { rssMb: 44, peakMb: 60, cpuPct: 1.5 } },
		{ at: iso(NOW - 2 * HOUR), memorySpell: { start: iso(NOW - 2 * HOUR - 300_000), end: iso(NOW - 2 * HOUR) } },
		{ at: iso(NOW - 4 * HOUR), cpuSpell: { start: iso(NOW - 4 * HOUR - 120_000), end: iso(NOW - 4 * HOUR) } },
	];
	writeFileSync(join(dir, "engine.log"), `${lines.map((l) => JSON.stringify(l)).join("\n")}\n`);
	if (status) {
		const rows = [
			{ kind: "worktrees", counts: { clearable: 2, backstop: 1, never: 0, kept: 3 }, bytes: { clearable: 5e9, backstop: 1e9, never: 0, kept: 2.5e9 }, sized: { clearable: 2, backstop: 1, never: 0, kept: 3 } },
			{ kind: "temp", counts: { clearable: 1, backstop: 0, never: 1, kept: 0 }, bytes: { clearable: 0, backstop: 0, never: 5e8, kept: 0 }, sized: { clearable: 0, backstop: 0, never: 1, kept: 0 } },
		];
		writeFileSync(join(dir, "status.json"), JSON.stringify({ at: iso(NOW - 0.2 * HOUR), rows }));
	}
	return dir;
}

test("score check: all 11 numbers agree between the app and the script, and each adds one true line", () => {
	const dir = folder();
	const r = scoreCheck({ dir, now: NOW });
	assert.deepEqual(r.lines.map((l) => l.case), CASES);
	assert.deepEqual(r.lines.filter((l) => !l.ok), []);
	// right: /w/one and /t/back (the later one) and server-c; wrong: the first /t/back (came back) and server-d (respawned).
	assert.equal(r.script.right, 3);
	assert.equal(r.script.wrong, 2);
	assert.equal(r.app.right, 3);
	assert.equal(r.app.wrong, 2);
	assert.equal(r.script.missed, 3);
	assert.equal(r.script["left-alone"], 4);
	assert.equal(r.script["disk-freed"], 4e9);
	assert.equal(r.script["memory-cleared"], 500);
	assert.equal(r.script["processor-recovered"], 12.5);
	assert.equal(r.script["programs-stopped"], 2);
	assert.equal(r.script["hot-times"], 2);
	assert.equal(r.script["memory-used"], 42);
	const saved = readResults(dir).filter((l) => l.check === "score");
	assert.equal(saved.length, 11);
	assert.ok(saved.every((l) => l.ok === true && typeof l.at === "string"));
	assert.deepEqual(Object.keys(saved[0]).sort(), ["at", "case", "check", "ok", "reason"]);
});

test("score check: left alone is an estimate in the app and the script while some left-alone folder is unsized", () => {
	const dir = folder();
	const status = JSON.parse(readFileSync(join(dir, "status.json"), "utf8"));
	status.rows[0].counts.kept = 5; // two more folders kept, with no size
	writeFileSync(join(dir, "status.json"), JSON.stringify(status));
	const r = scoreCheck({ dir, now: NOW });
	assert.ok(r.app.unclassifiedGb > 0);
	assert.equal(r.app.unclassifiedRule, "estimated");
	assert.equal(r.script["left-alone"], r.app.unclassifiedGb);
	assert.equal(r.lines.find((l) => l.case === "left-alone").ok, true);
});

test("score check: left alone says measured when every folder is sized", () => {
	const r = scoreCheck({ dir: folder(), now: NOW });
	assert.equal(r.app.unclassifiedRule, "measured");
});

test("score check: a number the log cannot give is false in the line and null in the app; processor recovered is 0", () => {
	const dir = folder({ status: false, cpu: false });
	const r = scoreCheck({ dir, now: NOW });
	const bad = r.lines.filter((l) => !l.ok).map((l) => l.case).sort();
	assert.deepEqual(bad, ["left-alone", "missed"]);
	assert.equal(r.app.missed, null);
	assert.equal(r.app.unclassifiedGb, null);
	assert.equal(r.app.cpuFreed, 0);
});

test("score check: an hours value that is no scorecard window is refused", () => {
	const dir = folder();
	const r1 = scoreCheck({ dir, now: NOW });
	assert.ok(r1.lines.every((l) => l.ok));
	assert.throws(() => scoreCheck({ dir, hours: 5, now: NOW }), /--hours/);
});

test("score hour: writes 11 score lines for 24 hours, skips under an hour, writes a fresh set after, and the engine's hour job calls it", () => {
	const dir = folder();
	const first = scoreHour({ dir, now: NOW });
	assert.equal(first.length, 11);
	assert.equal(readResults(dir).filter((l) => l.check === "score").length, 11);
	assert.equal(scoreHour({ dir, now: NOW + 59 * 60_000 }), null);
	assert.equal(readResults(dir).filter((l) => l.check === "score").length, 11);
	assert.equal(scoreHour({ dir, now: NOW + HOUR })?.length, 11);
	assert.equal(readResults(dir).filter((l) => l.check === "score").length, 22);
	assert.match(readFileSync(new URL("../src/daemon.mjs", import.meta.url), "utf8"), /scoreHour\(\{ dir \}\)/);
});

test("score hour: an empty number is ok:false in its line, never hidden", () => {
	const dir = folder({ status: false, cpu: false });
	const lines = scoreHour({ dir, now: NOW });
	assert.deepEqual(lines.filter((l) => !l.ok).map((l) => l.case).sort(), ["left-alone", "missed"]);
	const saved = readResults(dir).filter((l) => l.check === "score");
	assert.equal(saved.length, 11);
	assert.equal(saved.filter((l) => l.ok === false).length, 2);
});

test("score check: a planted log with a kept end, a respawned end and two ends of one program gives equal numbers", () => {
	const dir = scratchDir("score-plant");
	const lines = [
		{ at: iso(NOW - 40 * 24 * HOUR), start: true },
		// stayed gone
		act(5, { act: "end", rule: "idle-tool-servers", subject: "process", target: "21 (kept-one)", freedMb: 300, freedCpuPct: 10 }),
		// respawned within 10 minutes: freed nothing (the respawn line names the full command)
		act(4, { act: "end", rule: "idle-tool-servers", subject: "process", target: "22 (node back.js)", freedMb: 200, freedCpuPct: 5 }),
		{ at: iso(NOW - 4 * HOUR + 5 * 60_000), relief: "respawning", name: "node /app/back.js --x" },
		// two ends of one program: the last one stayed gone
		act(3, { act: "end", rule: "idle-tool-servers", subject: "process", target: "23 (twice)", freedMb: 40, freedCpuPct: 1 }),
		act(1, { act: "end", rule: "idle-tool-servers", subject: "process", target: "23 (twice)", freedMb: 50, freedCpuPct: 2 }),
		// a folder that came back
		act(2, { act: "remove", rule: "temp", target: "/t/x", freedBytes: 1e9 }),
		act(1.5, { act: "remove", rule: "temp", target: "/t/x", freedBytes: 2e9 }),
		{ at: iso(NOW - 3 * HOUR), self: { rssMb: 40, peakMb: 55, cpuPct: 0.5 } },
		{ at: iso(NOW - 2 * HOUR), memorySpell: { start: iso(NOW - 2 * HOUR - 300_000), end: iso(NOW - 2 * HOUR) } },
	];
	writeFileSync(join(dir, "engine.log"), `${lines.map((l) => JSON.stringify(l)).join("\n")}\n`);
	const r = scoreCheck({ dir, now: NOW });
	const open = ["left-alone", "missed"];
	for (const c of CASES.filter((x) => !open.includes(x))) assert.ok(Math.abs(r.app[FIELD[c]] - r.script[c]) < 1e-9, `${c}: app ${r.app[FIELD[c]]} script ${r.script[c]}`);
	// right: kept-one, twice (its last end), the second /t/x. wrong: the respawned one and the first /t/x.
	assert.equal(r.script.right, 3);
	assert.equal(r.script.wrong, 2);
	assert.equal(r.script["programs-stopped"], 3);
	assert.equal(r.script["memory-cleared"], 350);
	assert.equal(r.script["processor-recovered"], 12);
	assert.equal(r.script["disk-freed"], 2e9);
});

test("score check: a Rust act that is later in time but earlier in the file counts as the last end, and each line carries a reason", () => {
	const dir = scratchDir("score-order");
	const end = (h, rule, freedMb) => ({ at: iso(NOW - h * HOUR), act: { done: true, act: "end", subject: "process", rule, target: `7 (server-e)`, freedMb } });
	// The Node log holds the later end; the Rust log holds the earlier one, so a list of Node lines then Rust lines puts the earlier end last.
	writeFileSync(join(dir, "engine.log"), `${[{ at: iso(NOW - 40 * 24 * HOUR), start: true }, end(1, "idle-tool-servers", 200)].map((l) => JSON.stringify(l)).join("\n")}\n`);
	writeFileSync(join(dir, "rust.log"), `${JSON.stringify(end(3, "other-rule", 50))}\n`);
	const r = scoreCheck({ dir, now: NOW });
	assert.equal(r.script["programs-stopped"], 1);
	assert.equal(r.script.right, 1);
	assert.equal(r.script["memory-cleared"], 200);
	assert.equal(r.app.right, 1);
	assert.equal(r.app.memoryFreedMb, 200);
	for (const l of r.lines.filter((x) => ["right", "wrong", "programs-stopped", "memory-cleared"].includes(x.case))) assert.deepEqual([l.ok, l.reason], [true, "same"], l.case);
	const empty = r.lines.find((l) => l.case === "missed");
	assert.deepEqual([empty.ok, empty.reason], [false, "both empty"]);
});

test("score check: a reason names which side is empty or the two values that differ", async () => {
	const { reasonOf } = await import("../src/score-check.mjs");
	assert.equal(reasonOf(1, 1, true), "same");
	assert.equal(reasonOf(null, 2, false), "app empty");
	assert.equal(reasonOf(2, null, false), "script empty");
	assert.equal(reasonOf(null, null, false), "both empty");
	assert.equal(reasonOf(2, 3, false), "differ app=2 script=3");
});

test("score check: a null line, a bare number and an array in the log are skipped like a broken line", () => {
	const dir = folder();
	const want = scoreCheck({ dir, now: NOW }).script;
	appendFileSync(join(dir, "engine.log"), 'null\n7\n[1]\n{"at":\n');
	appendFileSync(join(dir, "rust.log"), "null\n");
	assert.deepEqual(scoreCheck({ dir, now: NOW }).script, want);
});

test("score check: hot spells of the Rust log count, and a spell both logs hold counts once", () => {
	const dir = scratchDir("score-spells");
	const spell = (h, minutes, shift = 0) => ({ at: iso(NOW - h * HOUR + shift), memorySpell: { start: iso(NOW - h * HOUR - minutes * 60_000 + shift), end: iso(NOW - h * HOUR + shift) } });
	writeFileSync(join(dir, "engine.log"), `${[{ at: iso(NOW - 40 * 24 * HOUR), start: true }, spell(2, 5)].map((l) => JSON.stringify(l)).join("\n")}\n`);
	// The same spell as the Node engine saw it, a second apart, and one only the Rust engine saw.
	writeFileSync(join(dir, "rust.log"), `${[spell(2, 5, 1000), spell(4, 3), { at: iso(NOW - 1 * HOUR), cpuSpell: { start: iso(NOW - HOUR - 60_000), end: iso(NOW - HOUR) } }].map((l) => JSON.stringify(l)).join("\n")}\n`);
	const r = scoreCheck({ dir, now: NOW });
	assert.equal(r.script["hot-times"], 3);
	assert.equal(r.app.hotTimes, 3);
	assert.equal(r.lines.find((l) => l.case === "hot-times").ok, true);
});

test("score check: ends on a log of 500,000 lines and gives the same 11 numbers as a short log", () => {
	const dir = folder();
	const want = scoreCheck({ dir, now: NOW }).script;
	// Old filler lines far outside the window, so the numbers stay the same.
	const filler = JSON.stringify({ at: iso(NOW - 30 * 24 * HOUR), note: "x" });
	appendFileSync(join(dir, "rust.log"), `${Array(250_000).fill(filler).join("\n")}\n`);
	appendFileSync(join(dir, "engine.log"), `${Array(250_000).fill(filler).join("\n")}\n`);
	const r = scoreCheck({ dir, now: NOW });
	assert.deepEqual(r.script, want);
	assert.deepEqual(r.lines.filter((l) => !l.ok), []);
});

test("score hour: a check that stops with an error writes one line that says so", () => {
	const dir = folder();
	// A time that is no date stops the scorecard read inside the check.
	assert.throws(() => scoreHour({ dir, now: NaN }));
	const saved = readResults(dir).filter((l) => l.check === "score");
	assert.equal(saved.length, 1);
	assert.equal(saved[0].case, "error");
	assert.equal(saved[0].ok, false);
	assert.match(saved[0].reason, /^stopped: /);
});

test("score hour: the engine's hour job runs it before the steps that are not guarded, so their fault cannot starve it", () => {
	const src = readFileSync(new URL("../src/daemon.mjs", import.meta.url), "utf8");
	const at = src.indexOf('attempt("scoreHour"');
	assert.ok(at > 0);
	assert.ok(at < src.indexOf("const line = await hour();"));
	assert.ok(at < src.indexOf("await sampleNode()"));
});
