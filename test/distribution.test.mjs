// The distribution dashboard's read, /v1/cleared (docs/api/openapi.json): the contract's example holds every split with an
// unknown part, the stand-in serves it, the engine answers it (empty until its history is kept), and the Swift model's
// made-up answer is that same example. The splits, periods, drill-down and the unknown part are tested in Swift
// (mac/Tests/SwarmJanitorCoreTests/DistributionTests.swift), which runs on macOS in CI.

import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { createApi } from "../src/api.mjs";
import { readResults } from "../src/results.mjs";
import { SPLITS as TOTAL_SPLITS, addAct, checkHours, checkSplits, createTotals, storeHours } from "../src/totals.mjs";
import { createStandin, examplesOf } from "../src/api-standin.mjs";
import { check, get, spec } from "./_lib/openapi.mjs";

const SPLITS = ["app", "type", "source", "company", "agent", "session", "rule"];
const example = () => examplesOf(spec())["/v1/cleared"].ok;

test("the contract's cleared example has every split, both outcomes, each measure and an unknown part", () => {
	const doc = spec();
	const ok = doc.paths["/v1/cleared"].get.responses[200].content["application/json"];
	assert.deepEqual(check(ok.schema, ok.example, doc), []);
	const items = ok.example.items;
	for (const split of SPLITS) {
		assert.ok(items.some((i) => typeof i[split] === "string"), `${split} has a value`);
		assert.ok(items.some((i) => i[split] === null), `${split} has an unknown line`);
	}
	assert.deepEqual([...new Set(items.map((i) => i.outcome))].sort(), ["cleared", "left"]);
	assert.ok(items.some((i) => i.bytes > 0) && items.some((i) => i.memoryMb > 0));
	assert.ok(items.filter((i) => i.outcome === "left").every((i) => i.reason), "what it left alone has its reason");
	assert.ok(ok.example.disk.length >= 2, "a free-disk line");
});

test("the stand-in serves the cleared example and pages it", async () => {
	const file = join(mkdtempSync(join(tmpdir(), "sj-dist-")), "s.sock");
	const standin = createStandin({ file });
	await standin.listen();
	try {
		const first = (await get(file, "/v1/cleared?limit=4")).body;
		assert.equal(first.items.length, 4);
		assert.equal(first.next, "4");
		const rest = (await get(file, "/v1/cleared?limit=4&after=4")).body;
		assert.deepEqual([...first.items, ...rest.items], example().items);
		assert.equal(rest.next, null);
	} finally {
		await standin.close();
	}
});

test("the engine answers cleared from the kept history: every field, kept items, the period, and free disk points", () => {
	const dir = mkdtempSync(join(tmpdir(), "sj-dist-"));
	const NOW = Date.parse("2026-12-28T12:30:00Z");
	const day = 86_400_000;
	const maker = { app: "Editor", company: "Acme", type: "build-cache", source: "tmp", agent: "desktop", session: "s-1" };
	const hours = new Map();
	addAct(hours, NOW - 60_000, { act: "remove", target: "/tmp/a", rule: "derived-data", maker, done: true, freedBytes: 2000 });
	addAct(hours, NOW - 60_000, { act: "end", target: "p", rule: "idle-process", maker: {}, done: true, freedMb: 640 });
	addAct(hours, NOW - 120_000, { act: "remove", target: "/tmp/b", rule: "derived-data", maker, done: false });
	addAct(hours, NOW - 3 * day, { act: "remove", target: "/tmp/c", rule: "old-worktree", maker: { type: "worktree" }, done: true, freedBytes: 300 });
	addAct(hours, NOW - 20 * day, { act: "remove", target: "/tmp/d", rule: "old-worktree", maker: {}, done: true, freedBytes: 50 });
	storeHours(dir, hours);
	const totals = createTotals({ dir, now: () => NOW });
	totals.free(118_000_000_000, NOW - 3_600_000);
	totals.free(121_000_000_000, NOW);
	totals.flush();
	const api = createApi({ dir, state: () => ({}), now: () => NOW });
	const read = (q) => api.answer("/v1/cleared", new URLSearchParams(q));
	const today = read("period=today").body;
	assert.equal(today.total, 3, "two cleared lines and one kept line today");
	assert.deepEqual(today.items.map((i) => i.outcome).sort(), ["cleared", "cleared", "left"]);
	const keys = ["at", "outcome", "count", "bytes", "memoryMb", "app", "type", "source", "company", "agent", "session", "rule", "what", "reason"];
	for (const i of today.items) assert.deepEqual(Object.keys(i).sort(), [...keys].sort());
	const full = today.items.find((i) => i.rule === "derived-data" && i.outcome === "cleared");
	assert.deepEqual([full.app, full.type, full.source, full.company, full.agent, full.session, full.bytes, full.count], ["Editor", "build-cache", "tmp", "Acme", "desktop", "s-1", 2000, 1]);
	const proc = today.items.find((i) => i.rule === "idle-process");
	assert.deepEqual([proc.app, proc.session, proc.memoryMb], [null, null, 640]);
	assert.equal(today.items.find((i) => i.outcome === "left").count, 1);
	assert.equal(read("period=7d").body.total, 4);
	assert.equal(read("period=30d").body.total, 5);
	assert.ok(today.disk.length >= 2 && today.disk.every((p) => p.freeBytes > 0 && typeof p.at === "string"));
	assert.equal(read("period=today&limit=1").body.items.length, 1);
	const doc = spec();
	assert.deepEqual(check(doc.paths["/v1/cleared"].get.responses[200].content["application/json"].schema, today, doc), []);
	assert.equal(api.answer("/v1/cleared").body.period, "7d");
	assert.equal(read("period=year").status, 400);
});

test("the split check adds up each split against the log and writes one line for each; an all-unknown split is false", () => {
	const dir = mkdtempSync(join(tmpdir(), "sj-dist-"));
	const NOW = Date.parse("2026-12-28T12:30:00Z");
	const at = (m) => new Date(NOW - m * 60_000).toISOString();
	const act = (m, rule, maker, extra) => JSON.stringify({ at: at(m), act: { act: "remove", target: `/tmp/${rule}`, rule, maker, done: true, ...extra } });
	const maker = { app: "Editor", company: "Acme", type: "build-cache", source: "tmp", agent: "desktop" };
	const lines = [act(300, "r0", maker, { freedBytes: 1 }), act(200, "r1", maker, { freedBytes: 100 }), act(150, "r2", maker, { freedBytes: 50 }), act(100, "r2", { ...maker, app: "Other" }, { freedBytes: 7 })];
	writeFileSync(join(dir, "engine.log"), `${lines.join("\n")}\n`);
	checkHours(dir, { now: NOW });
	const written = checkSplits(dir, { now: NOW });
	assert.deepEqual(written.map((l) => l.case), TOTAL_SPLITS);
	const by = Object.fromEntries(written.map((l) => [l.case, l.ok]));
	assert.equal(by.app, true);
	assert.equal(by.session, false, "every session is unknown");
	assert.equal(by.rule, true);
	const saved = readResults(dir).filter((r) => r.check === "split");
	assert.deepEqual(saved.map((r) => r.case), TOTAL_SPLITS);
	assert.ok(saved.every((r) => typeof r.ok === "boolean" && typeof r.at === "string"));
});

test("a window of only stopped programs names their source, agent and session 'program' and all seven splits pass; a folder of unknown source still fails", () => {
	const NOW = Date.parse("2026-12-28T12:30:00Z");
	const at = (m) => new Date(NOW - m * 60_000).toISOString();
	const run = (maker, extra) => {
		const dir = mkdtempSync(join(tmpdir(), "sj-dist-"));
		const act = (m, rule, freed) => JSON.stringify({ at: at(m), act: { target: `/tmp/${rule}`, rule, maker, done: true, ...freed, ...extra } });
		writeFileSync(join(dir, "engine.log"), `${[act(300, "r0", { freedMb: 1 }), act(200, "r1", { freedMb: 100 }), act(150, "r1", { freedMb: 50 })].join("\n")}\n`);
		checkHours(dir, { now: NOW });
		return Object.fromEntries(checkSplits(dir, { now: NOW }).map((l) => [l.case, l.ok]));
	};
	const proc = run({ type: "process", app: "Browser", company: "Acme" }, { act: "end" });
	assert.deepEqual(Object.values(proc), TOTAL_SPLITS.map(() => true));
	const folder = run({ type: "build-cache", app: "Editor", company: "Acme" }, { act: "remove", freedBytes: 5 });
	assert.equal(folder.source, false);
});

test("the Swift model's made-up answer is the contract's example, and the view reads only the API", () => {
	const swift = readFileSync(new URL("../mac/Sources/SwarmJanitorCore/Distribution.swift", import.meta.url), "utf8");
	const block = swift.split('madeUpCleared = Data("""')[1].split('"""')[0];
	assert.deepEqual(JSON.parse(block), example());
	for (const split of SPLITS) assert.ok(swift.includes(`case ${SPLITS.join(", ")}`) && swift.includes(`case .${split}:`), split);
	const view = readFileSync(new URL("../mac/Sources/App/DistributionView.swift", import.meta.url), "utf8");
	assert.ok(view.includes("Distribution."));
});
