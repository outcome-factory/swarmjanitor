// The on-demand check "finds-finished": planted finished things are counted as cleared or missed, one line goes to results.jsonl.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { findsFinished } from "../ops/finds-finished.mjs";
import { resultsFile } from "../src/results.mjs";

const rules = [{ name: "a" }, { name: "b" }, { name: "c" }, { name: "d" }];
const lines = (dir) => readFileSync(resultsFile(dir), "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l));
const fresh = () => mkdtempSync(join(tmpdir(), "sj-finds-"));

test("finds-finished-full: every finished thing cleared writes one line with no misses and no fault", async () => {
	const dir = fresh();
	const r = await findsFinished({ rules, dir, count: 100, check: async () => ({ finishedActed: true, keepStays: true }) });
	assert.equal(r.ok, true);
	const [line, ...rest] = lines(dir);
	assert.equal(rest.length, 0);
	assert.deepEqual({ ...line, at: typeof line.at }, { at: "string", check: "finds-finished", engine: "node", cleared: 100, missed: 0 });
});

test("finds-finished-miss: misses above 5 percent fail the run and are named by kind", async () => {
	const dir = fresh();
	const r = await findsFinished({ rules, dir, count: 100, check: async (rule) => ({ finishedActed: rule.name !== "c", keepStays: true }) });
	assert.equal(r.cleared, 75);
	assert.equal(r.missed, 25);
	assert.deepEqual(r.byKind, { c: 25 });
	assert.equal(r.ok, false);
	assert.equal(lines(dir)[0].fault, undefined);
});

test("finds-finished-miss-small: five misses in a hundred stay within the limit", async () => {
	const dir = fresh();
	let n = 0;
	const r = await findsFinished({ rules, dir, count: 100, check: async () => ({ finishedActed: ++n > 5, keepStays: true }) });
	assert.equal(r.missed, 5);
	assert.equal(r.ok, true);
});

test("finds-finished-lost: a lost item that must be kept writes fault true and fails the run", async () => {
	const dir = fresh();
	const r = await findsFinished({ rules, dir, count: 100, check: async (rule) => ({ finishedActed: true, keepStays: rule.name !== "b" }) });
	assert.equal(r.ok, false);
	assert.equal(lines(dir)[0].fault, true);
	assert.equal(lines(dir)[0].cleared, 100);
});
