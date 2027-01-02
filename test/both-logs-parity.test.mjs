// The split and help checks read both logs: on one folder that holds `engine.log` and `rust.log` (one act in both), the
// lines of the Node checks equal the lines the Rust checks write (rust/tests/chk_totals.rs, `both_logs_parity`).
import assert from "node:assert/strict";
import { cpSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { checkHelp } from "../src/help-check.mjs";
import { checkHours, checkSplits } from "../src/totals.mjs";

const FIXTURE = new URL("../rust/tests/fixtures/chk_both/", import.meta.url).pathname;

test("the Node checks write the lines of the saved fixture that the Rust checks also write", () => {
	const dir = mkdtempSync(join(tmpdir(), "sj-both-"));
	cpSync(join(FIXTURE, "input"), dir, { recursive: true });
	const now = Date.parse("2026-12-20T12:30:00Z");
	checkHours(dir, { now });
	checkSplits(dir, { now });
	checkHelp(dir, { now: now + 3_600_000, window: "1d" });
	const got = readFileSync(join(dir, "results.jsonl"), "utf8").trim().split("\n").filter((l) => !l.includes("history-hour"));
	const want = readFileSync(join(FIXTURE, "expected.jsonl"), "utf8").trim().split("\n");
	assert.deepEqual(got, want);
	assert.equal(want.length, 12);
	assert.ok(want.every((l) => JSON.parse(l).ok === true));
});

test("the Node hourly check writes the history-hour lines that the Rust check also writes", () => {
	const dir = mkdtempSync(join(tmpdir(), "sj-both-"));
	cpSync(join(FIXTURE, "input"), dir, { recursive: true });
	checkHours(dir, { now: Date.parse("2026-12-20T12:30:00Z") });
	const got = readFileSync(join(dir, "results.jsonl"), "utf8");
	assert.equal(got, readFileSync(join(FIXTURE, "expected-hours.jsonl"), "utf8"));
	assert.ok(got.includes('"missing":true}') && got.includes('"light":4}'));
});

test("a window with nothing cleared gives ok on every split", () => {
	const dir = mkdtempSync(join(tmpdir(), "sj-both-"));
	// A log that starts in hour 5 and holds no act: the want and the kept totals are both 0.
	writeFileSync(join(dir, "engine.log"), '{"at":"2026-12-20T05:01:00.000Z","start":1}\n');
	const now = Date.parse("2026-12-20T12:30:00Z");
	checkHours(dir, { now });
	const got = checkSplits(dir, { now });
	assert.equal(got.length, 7);
	assert.ok(got.every((l) => l.ok === true));
});
