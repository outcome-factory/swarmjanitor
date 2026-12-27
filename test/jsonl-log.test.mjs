import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { createFactsLog } from "../src/choices.mjs";
import { appendHistory, historyFile, readHistory } from "../src/history.mjs";
import { jsonlLog } from "../src/jsonl-log.mjs";
import { appendResult, appendResults, readResults } from "../src/results.mjs";

test("a write that fails is lost without an error in all three logs", () => {
	const root = mkdtempSync(join(tmpdir(), "jl-"));
	// A file where the settings folder should be: every write under it fails.
	const dir = join(root, "blocked");
	writeFileSync(dir, "x");
	assert.doesNotThrow(() => appendHistory(dir, { loop: "slow", rules: {} }));
	assert.doesNotThrow(() => appendResult(dir, { check: "c" }));
	assert.equal(appendResults(dir, [{ check: "c" }]), 0);
	assert.doesNotThrow(() => createFactsLog(dir).sink("x", { path: "/a/b", look: { owners: [] }, memo: {} }, { remove: true }));
	assert.deepEqual(readHistory(dir), []);
	assert.deepEqual(readResults(dir), []);
	assert.equal(jsonlLog(join(dir, "f.jsonl")).append({ a: 1 }), 0);
});

test("append makes the folder, rolls at the size and read skips broken lines", () => {
	const dir = join(mkdtempSync(join(tmpdir(), "jl-")), "sub");
	const log = jsonlLog(join(dir, "f.jsonl"), { rollBytes: 20 });
	assert.equal(log.append([{ n: 1 }, { n: 2 }, { n: 3 }]), 3);
	assert.equal(log.append({ n: 4 }), 1);
	writeFileSync(join(dir, "f.jsonl"), `${readFileSync(join(dir, "f.jsonl"), "utf8")}broken\n`);
	assert.deepEqual(readdirSync(dir).sort(), ["f.jsonl", "f.jsonl.1"]);
	assert.deepEqual(log.read().map((l) => l.n), [1, 2, 3, 4]);
});
