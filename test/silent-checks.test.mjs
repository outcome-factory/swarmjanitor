// `status.json` names a check that wrote nothing for 3 hours (`silent`), and a walk's rewrite keeps the names.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { HOURLY_CHECKS, markSilent, silentChecks, statusFile, writeStatus } from "../src/status.mjs";

const NOW = Date.parse("2026-12-31T12:00:00Z");
const ago = (h) => new Date(NOW - h * 3_600_000).toISOString();
const lines = (rows) => `${rows.map((r) => JSON.stringify(r)).join("\n")}\n`;
const home = () => mkdtempSync(join(tmpdir(), "silent-"));
const status = (dir) => JSON.parse(readFileSync(statusFile(dir), "utf8"));

test("silent-check: a check with no line for 3 hours is named in status.json, and leaves it when it writes again", () => {
	const dir = home();
	writeFileSync(statusFile(dir), `${JSON.stringify({ at: "x", rows: [{ agent: null, session: null, kind: "k" }] })}\n`);
	const fresh = HOURLY_CHECKS.filter((c) => c !== "split" && c !== "help");
	writeFileSync(join(dir, "results.jsonl"), lines([...fresh.map((check) => ({ at: ago(1), check })), { at: ago(4), check: "split" }, { at: ago(5), check: "help" }]));
	assert.deepEqual(markSilent(dir, NOW), ["help", "split"]);
	assert.deepEqual(status(dir).silent, ["help", "split"]);
	assert.equal(status(dir).rows.length, 1, "the rows stay");
	// A walk's rewrite keeps the names until the next look.
	writeStatus(dir, [], new Date(NOW));
	assert.deepEqual(status(dir).silent, ["help", "split"]);
	// Both write again: the names go.
	writeFileSync(join(dir, "results.jsonl"), lines(HOURLY_CHECKS.map((check) => ({ at: ago(0.5), check }))));
	assert.deepEqual(markSilent(dir, NOW), []);
	assert.equal("silent" in status(dir), false);
});

test("silent-check: no results file names every check, and a missing status file is left alone", () => {
	const dir = home();
	assert.deepEqual(silentChecks(dir, NOW), [...HOURLY_CHECKS]);
	assert.deepEqual(markSilent(dir, NOW), [...HOURLY_CHECKS]);
	mkdirSync(join(dir, "x"));
});
