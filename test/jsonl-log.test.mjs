// The one JSONL log owner: append, roll, prune and read, and the one error rule the three logs share.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { appendFileSync, existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { createFactsLog } from "../src/choices.mjs";
import { appendHistory, readHistory } from "../src/history.mjs";
import { jsonlLog } from "../src/jsonl-log.mjs";
import { appendResult, appendResults, readResults } from "../src/results.mjs";

test("jsonl-log: append makes the folder, rolls at the mark, reads both files oldest first and skips a broken line", () => {
	const dir = join(mkdtempSync(join(tmpdir(), "jl-")), "sub");
	const log = jsonlLog(join(dir, "a.jsonl"), { rollBytes: 30 });
	assert.equal(log.append({ n: 1 }, { n: 2 }, { n: 3 }), 3);
	appendFileSync(log.file, "not json\nnull\n");
	assert.equal(log.append({ n: 4 }), 1);
	assert.ok(existsSync(`${log.file}.1`));
	assert.deepEqual(log.read().map((r) => r.n), [1, 2, 3, 4]);
});

test("jsonl-log: prune drops lines older than keepMs and keeps the rest", () => {
	const dir = mkdtempSync(join(tmpdir(), "jl-"));
	const file = join(dir, "b.jsonl");
	writeFileSync(file, `${JSON.stringify({ at: "2026-01-01T00:00:00Z" })}\n${JSON.stringify({ at: "2026-12-01T00:00:00Z" })}\n`);
	assert.equal(jsonlLog(file, { keepMs: 86_400_000 }).prune(Date.parse("2026-12-01T12:00:00Z")), 1);
	assert.equal(readFileSync(file, "utf8").trim().split("\n").length, 1);
});

test("jsonl-log: a write that fails is lost without an error in history, results and choice facts alike", () => {
	const base = mkdtempSync(join(tmpdir(), "jl-"));
	// A folder path that is a file: the folder cannot be made, so every write fails.
	const dir = join(base, "blocked");
	writeFileSync(dir, "x");
	assert.doesNotThrow(() => appendHistory(dir, { loop: "slow", rules: {} }));
	assert.doesNotThrow(() => appendResult(dir, { check: "c" }));
	assert.equal(appendResults(dir, [{ check: "c" }]), 0);
	const facts = createFactsLog(dir);
	assert.doesNotThrow(() => facts.sink("x", { path: "/a/b", look: { owners: [] } }, { remove: true }));
	assert.deepEqual(readHistory(dir), []);
	assert.deepEqual(readResults(dir), []);
});
