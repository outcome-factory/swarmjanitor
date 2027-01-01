// The "removals" check: ten minutes after each removal or stop, was the thing used again? One line each hour, and a
// fault line (a rule, never a path) for each item that came back or planted item that was lost.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { createRelief } from "../src/relief.mjs";
import { appendResult, createRemovalsCheck, pruneResults, resultsFile } from "../src/results.mjs";

const lines = (dir) => readFileSync(resultsFile(dir), "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l));

function rig() {
	const dir = mkdtempSync(join(tmpdir(), "sj-results-"));
	let t = Date.now();
	const now = () => t;
	const check = createRemovalsCheck({ dir, now });
	const relief = createRelief({ now, onChecked: (r) => check.checked(r), act: async (item) => (item.path ? { removed: true } : { ended: "stopped" }) });
	return { dir, check, relief, add: (ms) => (t += ms), now };
}
const prog = (pid, command, rule) => ({ pid, startKey: `k${pid}`, command, rule, act: "end", waste: true });
const folder = (path, rule) => ({ path, rule, verdict: { bytes: 5e6, waste: true, act: "remove" } });

test("a clean hour adds one line with the counts of removals and stops checked", async () => {
	const { dir, check, relief, add } = rig();
	await relief.run([folder(join(dir, "gone-a"), "r-a"), prog(5, "/opt/job --x", "r-p")]);
	add(11 * 60_000);
	relief.observe({ processes: [] });
	check.hour();
	const [line, ...rest] = lines(dir);
	assert.equal(rest.length, 0);
	assert.deepEqual({ ...line, at: undefined }, { at: undefined, check: "removals", engine: "node", n: 2, stops: 1 });
	// The next hour starts again from zero, and an hour with nothing checked still adds its line.
	check.hour();
	assert.deepEqual({ ...lines(dir)[1], at: undefined }, { at: undefined, check: "removals", engine: "node", n: 0, stops: 0 });
});

test("a folder that is there again and newer than its removal is a fault named by its rule, with no path", async () => {
	const { dir, check, relief, add } = rig();
	const path = join(dir, "back");
	await relief.run([folder(path, "dev-caches")]);
	add(-60_000); // the removal is a minute before the folder is made again
	mkdirSync(path);
	add(60_000);
	relief.observe();
	check.hour();
	const got = lines(dir);
	assert.deepEqual({ ...got[0], at: undefined }, { at: undefined, check: "removals", engine: "node", fault: true, rule: "dev-caches", item: "folder", inputs: { kind: "folder", idle: false, last: "back" }, backSec: 0 });
	assert.equal(got[1].n, 1);
	assert.ok(!readFileSync(resultsFile(dir), "utf8").includes(path));
});

test("a folder from before the removal does not count as back", async () => {
	const { dir, check, relief, add } = rig();
	const path = join(dir, "old");
	mkdirSync(path);
	add(3_600_000); // the removal is an hour after the folder was last touched
	await relief.run([folder(path, "dev-caches")]);
	relief.observe();
	check.hour();
	assert.equal(lines(dir).filter((l) => l.fault).length, 0);
});

test("a program that runs again under a live owner is a fault; one started by launchd is a scheduled job", async () => {
	const { dir, check, relief, add } = rig();
	await relief.run([prog(7, "/opt/server --port 1", "idle-servers"), prog(8, "/opt/nightly --run", "old-jobs")]);
	add(2 * 60_000);
	const t = add(0);
	relief.observe({
		processes: [
			{ pid: 100, ppid: 1, command: "/Applications/Editor", started: 0 },
			{ pid: 201, ppid: 100, command: "/opt/server --port 1", started: t },
			{ pid: 202, ppid: 1, command: "/opt/nightly --run", started: t },
		],
	});
	check.hour();
	const got = lines(dir);
	const faults = got.filter((l) => l.fault);
	assert.equal(faults.length, 1);
	assert.deepEqual({ ...faults[0], at: undefined }, { at: undefined, check: "removals", engine: "node", fault: true, rule: "idle-servers", item: "program", inputs: { kind: "program" }, backSec: 120 });
	// Both came back and were both checked.
	assert.deepEqual({ n: got.at(-1).n, stops: got.at(-1).stops }, { n: 2, stops: 2 });
});

test("a lost planted item adds a fault line with its name as the rule", () => {
	const { dir, check } = rig();
	check.lost(["unsaved", "live"]);
	assert.deepEqual(lines(dir).map((l) => [l.fault, l.rule, l.item]), [[true, "unsaved", "planted"], [true, "live", "planted"]]);
});

test("lines older than 60 days are dropped at the hour, and the file is append only otherwise", () => {
	const dir = mkdtempSync(join(tmpdir(), "sj-results-"));
	const now = () => Date.parse("2026-12-27T00:00:00Z");
	writeFileSync(resultsFile(dir), `${JSON.stringify({ at: "2026-09-01T00:00:00.000Z", check: "removals", n: 9 })}\nnot json\n`);
	appendResult(dir, { check: "removals", n: 1 }, { now });
	assert.equal(readFileSync(resultsFile(dir), "utf8").split("\n").filter(Boolean).length, 3);
	pruneResults(dir, { now });
	assert.deepEqual(lines(dir).map((l) => l.n), [1]);
});

test("a restart in the middle of the ten minutes still counts the removal and finds the folder that came back", async () => {
	const dir = mkdtempSync(join(tmpdir(), "sj-restart-"));
	let t = Date.now();
	const now = () => t;
	const start = () => {
		const check = createRemovalsCheck({ dir, now });
		const relief = createRelief({ dir, now, onChecked: (r) => check.checked(r), act: async (item) => (item.path ? { removed: true } : { ended: "stopped" }) });
		return { check, relief };
	};
	const path = join(dir, "back-after-restart");
	const first = start();
	await first.relief.run([folder(path, "dev-caches"), folder(join(dir, "stays-gone"), "r-b"), prog(7, "/opt/job --y", "r-p")]);
	t += 60_000;
	mkdirSync(path);
	// The engine restarts here: new objects read their state from the settings folder.
	t += 60_000;
	const second = start();
	t += 11 * 60_000;
	second.relief.observe({ processes: [] });
	second.check.hour();
	const got = lines(dir);
	assert.deepEqual({ ...got[0], at: undefined }, { at: undefined, check: "removals", engine: "node", fault: true, rule: "dev-caches", item: "folder", inputs: { kind: "folder", idle: false, last: "back-after-restart" }, backSec: 780 });
	assert.deepEqual({ ...got[1], at: undefined }, { at: undefined, check: "removals", engine: "node", n: 3, stops: 1 });
	assert.ok(!readFileSync(resultsFile(dir), "utf8").includes(path));
});

test("a fault line names the decision inputs and the seconds until the item came back, and no path or command", async () => {
	const { dir, check, relief, add } = rig();
	const started = Date.now() - 3_600_000;
	await relief.run([{ ...prog(9, "/opt/server --token x", "idle-tool-servers"), started, copyPid: 9 }, { ...folder(join(dir, "back-b"), "rebuildable-folders"), name: "node_modules", verdict: { bytes: 5e6, waste: false, act: "remove", idle: true } }], { pressed: () => true });
	add(-60_000); // the removal is a minute before the folder is made again
	mkdirSync(join(dir, "back-b"));
	const t = add(150_000);
	relief.observe({ processes: [{ pid: 50, ppid: 1, command: "/Applications/Editor", started: 0 }, { pid: 51, ppid: 50, command: "/opt/server --token x", started: t }] });
	check.hour();
	const faults = lines(dir).filter((l) => l.fault);
	const prog1 = faults.find((l) => l.item === "program");
	const fold = faults.find((l) => l.item === "folder");
	assert.deepEqual(prog1.inputs, { kind: "tool-server", ageSec: 3600 });
	assert.equal(prog1.backSec, 90);
	assert.deepEqual(fold.inputs, { kind: "node_modules", idle: true, last: "back-b" });
	assert.equal(fold.backSec, 90);
	const text = readFileSync(resultsFile(dir), "utf8");
	assert.ok(!text.includes(dir) && !text.includes("--token"));
});

test("a fault line of a folder that came back holds its last name when that is safe, and nothing else of the path", async () => {
	const { dir, check, relief, add } = rig();
	const plain = join(dir, "compile-cache");
	const odd = join(dir, "Jo Smith 20261231123456");
	await relief.run([folder(plain, "private-tmp-folders"), folder(odd, "temp-entries")]);
	add(-60_000);
	mkdirSync(plain);
	mkdirSync(odd);
	add(60_000);
	relief.observe();
	check.hour();
	const faults = lines(dir).filter((l) => l.fault);
	assert.deepEqual(faults.map((l) => l.inputs), [{ kind: "folder", idle: false, last: "compile-cache" }, { kind: "folder", idle: false }]);
	const text = readFileSync(resultsFile(dir), "utf8");
	assert.ok(!text.includes("Smith") && !text.includes(dir));
});
