// The "how much it helped" panel (src/help.mjs, GET /v1/help): on a recorded log in the live line shapes
// (test/cases/help-engine.jsonl) the panel gives the same numbers as the separate script (scripts/help-check.mjs), which
// works them out again from the raw lines; each number carries its explanation; no text claims more agents or tokens.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdtempSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { check } from "./_lib/openapi.mjs";
import { createApi } from "../src/api.mjs";
import { diskFullAt, EXPLAIN, HELP_CASES } from "../src/help.mjs";
import { readResults } from "../src/results.mjs";
import { compareHelp, plainNumbers } from "../scripts/help-check.mjs";

const NOW = Date.UTC(2026, 11, 24, 12, 0, 0);
const GB = 1e9;
const here = (p) => new URL(`../${p}`, import.meta.url);
const folder = (log = true) => {
	const dir = mkdtempSync(join(tmpdir(), "help-"));
	if (log) copyFileSync(here("test/cases/help-engine.jsonl"), join(dir, "engine.log"));
	return dir;
};
const panel = (dir, window = "1w") => createApi({ dir, state: () => ({}), now: () => NOW }).answer("/v1/help").body.windows.find((w) => w.window === window);

test("help: on a recorded log the panel gives the numbers of the separate script", () => {
	const dir = folder();
	const results = compareHelp({ dir, now: NOW, window: "1w" });
	assert.deepEqual(results.map((r) => r.case), HELP_CASES);
	for (const r of results) assert.equal(r.ok, true, `${r.case}: ${r.plain} against ${r.panel}`);
	// the plain sums, checked by hand: 3 + 2 + 1 + 4 GB, and the second removal of a folder that came back counts once (5 GB)
	const w = panel(dir);
	assert.equal(w.space.bytes, 15 * GB);
	// a server that started again within ten minutes won nothing: 600 + 900 MB
	assert.equal(w.memory.mb, 1500);
	// a memory spell and a CPU spell that overlap count once (11 minutes), then one of 3 minutes
	assert.equal(w.hot.seconds, 11 * 60 + 180);
	assert.equal(w.makers.companies[0].name, "Alpha Co");
	assert.equal(w.makers.companies[0].share, 46.7);
	assert.deepEqual(w.makers.companies.map((c) => c.name), ["Alpha Co", "Beta Co", "unknown"]);
	assert.equal(w.makers.sources[0].name, "host/team/alpha");
	assert.equal(w.diskFull.kind, "reached");
	// per day is the space over the days the log covers (hours with a line, over 24)
	assert.ok(w.space.perDayBytes > w.space.bytes);
});

test("help: each number has its explanation, and the answer says how the disk date is worked out", () => {
	const dir = folder();
	const body = createApi({ dir, state: () => ({}), now: () => NOW }).answer("/v1/help").body;
	for (const k of ["space", "diskFull", "memory", "hotTime", "makerShare"]) assert.ok(body.explain[k].length > 40, k);
	assert.deepEqual(body.explain, { ...EXPLAIN });
	assert.match(body.explain.diskFull, /assumes the leftovers would have stayed/);
	assert.match(body.explain.diskFull, /less|take away/);
});

test("help: a number the log does not hold is null, never 0, and its case is false", () => {
	const dir = folder(false);
	const w = panel(dir);
	assert.equal(w.covered, false);
	for (const k of ["space", "diskFull", "memory", "hot", "makers"]) assert.equal(w[k], null, k);
	const dir2 = folder();
	writeFileSync(join(dir2, "engine.log"), `${JSON.stringify({ at: new Date(NOW - 3_600_000).toISOString(), self: { rssMb: 40 } })}\n`);
	for (const r of compareHelp({ dir: dir2, now: NOW })) assert.equal(r.ok, false, r.case);
});

test("help: the disk date is reached, projected or empty", () => {
	const t = (h) => Date.UTC(2026, 11, 24, h);
	assert.deepEqual(diskFullAt([{ t: t(0), free: 10 * GB, cleared: 0 }, { t: t(1), free: 12 * GB, cleared: 5 * GB }, { t: t(2), free: 14 * GB, cleared: 15 * GB }]), { at: new Date(t(2)).toISOString(), kind: "reached" });
	// 10 GB less 2 GB an hour: zero at hour 5
	assert.deepEqual(diskFullAt([{ t: t(0), free: 10 * GB, cleared: 0 }, { t: t(1), free: 8 * GB, cleared: 0 }]), { at: new Date(t(5)).toISOString(), kind: "projected" });
	assert.deepEqual(diskFullAt([{ t: t(0), free: 10 * GB, cleared: 0 }, { t: t(1), free: 12 * GB, cleared: 0 }]), { at: null, kind: null });
	assert.deepEqual(diskFullAt([{ t: t(0), free: 10 * GB, cleared: 0 }]), { at: null, kind: null });
});

test("help: the script adds one line for each number to results.jsonl, append only", () => {
	const dir = folder();
	const run = () => execFileSync(process.execPath, [new URL("../scripts/help-check.mjs", import.meta.url).pathname, "--dir", dir, "--now", new Date(NOW).toISOString()], { encoding: "utf8" });
	const out = run();
	assert.equal(out.split("\n").filter((l) => l.startsWith("ok")).length, 5);
	const first = readResults(dir);
	assert.equal(first.length, 5);
	for (const line of first) assert.deepEqual(Object.keys(line), ["at", "check", "case", "ok"]);
	assert.deepEqual(first.map((l) => l.case), HELP_CASES);
	assert.ok(first.every((l) => l.check === "help" && l.ok === true));
	run();
	assert.equal(readResults(dir).length, 10);
	assert.equal(readFileSync(join(dir, "results.jsonl"), "utf8").trim().split("\n").length, 10);
	// the script's own sums are the ones the test worked out by hand
	assert.equal(plainNumbers(dir, NOW - 7 * 86_400_000, NOW).space, 15 * GB);
});

test("no text in the app claims more agents or more tokens", () => {
	const files = [];
	const walk = (rel) => {
		for (const name of readdirSync(here(rel))) {
			const p = `${rel}/${name}`;
			if (statSync(here(p)).isDirectory()) walk(p);
			else if (/\.(mjs|json|html|swift|md|css)$/.test(name)) files.push(p);
		}
	};
	for (const d of ["src", "site", "mac/Sources"]) walk(d);
	files.push("README.md");
	assert.ok(files.length > 20);
	for (const f of files) {
		const text = readFileSync(here(f), "utf8");
		assert.doesNotMatch(text, /\b(more|extra|additional)\s+(agents|tokens)\b|\b(agents|tokens)\s+(more|saved|won|gained)\b/i, f);
	}
});

test("the window reads /v1/help from the contract, shows each number with its explanation, and its made-up answer keeps the contract", () => {
	const doc = JSON.parse(readFileSync(here("docs/api/openapi.json"), "utf8"));
	assert.ok(doc.paths["/v1/help"].get);
	const swift = readFileSync(here("mac/Sources/SwarmJanitorCore/Help.swift"), "utf8");
	assert.ok(swift.includes('"/v1/help"'));
	const made = JSON.parse(/Data\("""\n([\s\S]*?)\n\s*"""\.utf8\)/.exec(swift)[1]);
	assert.deepEqual(check(doc.components.schemas.Help, made, doc), []);
	const view = readFileSync(here("mac/Sources/App/Window.swift"), "utf8");
	assert.match(view, /HelpSection\(help: model\.snapshot\?\.help/);
	assert.match(view, /DisclosureGroup/);
	assert.match(swift, /Disk would have been full/);
	assert.match(swift, /\.hot\?\.seconds/);
});

test("help: the hourly step writes one line for each of the 5 cases and nothing twice in one hour", async () => {
	const { checkHelp } = await import("../src/help-check.mjs");
	const dir = folder();
	const first = checkHelp(dir, { now: NOW, window: "1w" });
	assert.deepEqual(first.map((l) => l.case), HELP_CASES);
	assert.ok(first.every((l) => l.check === "help" && l.ok === true));
	assert.equal(readResults(dir).filter((r) => r.check === "help").length, 5);
	// the same hour again writes nothing; the next hour writes 5 more
	assert.deepEqual(checkHelp(dir, { now: NOW + 600_000, window: "1w" }), []);
	assert.equal(checkHelp(dir, { now: NOW + 3_600_000, window: "1w" }).length, 5);
	assert.equal(readResults(dir).filter((r) => r.check === "help").length, 10);
	// a folder with no log gives 5 false lines, never none
	const empty = checkHelp(folder(false), { now: NOW });
	assert.equal(empty.length, 5);
	assert.ok(empty.every((l) => l.ok === false));
});

test("help: a process of the same rule and name ended twice under different pids within a day counts once, in the panel and in the check", () => {
	const dir = folder(false);
	const end = (h, pid, mb) => JSON.stringify({ at: new Date(NOW - h * 3_600_000).toISOString(), act: { act: "end", subject: "process", rule: "idle-tool-servers", target: `${pid} (node land.mjs)`, done: true, freedMb: mb } });
	const other = JSON.stringify({ at: new Date(NOW - 2 * 3_600_000).toISOString(), act: { act: "end", subject: "process", rule: "idle-tool-servers", target: "900 (node other.mjs)", done: true, freedMb: 7 } });
	writeFileSync(join(dir, "engine.log"), `${[end(5, 301, 15), end(4, 302, 15), other].join("\n")}\n`);
	const plain = plainNumbers(dir, NOW - 6 * 3_600_000, NOW).memory;
	const shown = panel(dir, "6h").memory.mb;
	assert.equal(shown, 22);
	assert.equal(plain, shown);
});

// Acts in only one of the two logs, and in both: the panel and the separate reading give the planted totals.
test("help: the acts of the light version's log count, alone and beside the engine log", () => {
	const at = (h, m = 0) => new Date(Date.UTC(2026, 11, 24, h, m)).toISOString();
	const remove = (h, target, bytes) => ({ at: at(h), act: { act: "remove", subject: "folder", rule: "test-folders", target, done: true, freedBytes: bytes, maker: { company: "Gamma Co", source: "host/team/gamma" } } });
	const end = (h, pid, mb) => ({ at: at(h), act: { act: "end", subject: "process", rule: "stale-servers", target: `${pid} (srv-${pid})`, done: true, freedMb: mb } });
	const write = (dir, name, lines) => writeFileSync(join(dir, name), `${lines.map((l) => JSON.stringify(l)).join("\n")}\n`);
	const nodeLines = [{ at: at(2), disk: { lowestBytes: 50 * GB } }, remove(3, "/w/n1", 2 * GB), end(4, 101, 300)];
	const lightLines = [remove(5, "/w/l1", 4 * GB), end(6, 202, 500), { at: at(7), disk: { lowestBytes: 1 } }];
	const run = (nodeIn, lightIn) => {
		const dir = mkdtempSync(join(tmpdir(), "help-"));
		if (nodeIn.length) write(dir, "engine.log", nodeIn);
		if (lightIn.length) write(dir, "rust.log", lightIn);
		const results = compareHelp({ dir, now: NOW, window: "1w" });
		return { dir, results, plain: plainNumbers(dir, NOW - 7 * 86_400_000, NOW), w: panel(dir) };
	};
	// only the light version's log holds acts
	const only = run([], lightLines);
	assert.equal(only.plain.space, 4 * GB);
	assert.equal(only.plain.memory, 500);
	assert.equal(only.w.space.bytes, 4 * GB);
	assert.equal(only.w.memory.mb, 500);
	for (const r of only.results.filter((x) => x.case === "space" || x.case === "memory")) assert.equal(r.ok, true, r.case);
	// acts in both logs add up
	const both = run(nodeLines, lightLines);
	assert.equal(both.plain.space, 6 * GB);
	assert.equal(both.plain.memory, 800);
	assert.equal(both.w.space.bytes, 6 * GB);
	assert.equal(both.w.memory.mb, 800);
	for (const r of both.results.filter((x) => x.case === "space" || x.case === "memory")) assert.equal(r.ok, true, r.case);
});
