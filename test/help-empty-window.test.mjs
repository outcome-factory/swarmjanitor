// The help check over a window that holds no clear: both sides empty agree ("none in window"), one side empty does not,
// and the hot time is the same number as in the light version's check (rust/src/chk_finds.rs, test `empty_window_agrees`).
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { compareHelp, checkHelp } from "../src/help-check.mjs";
import { readResults } from "../src/results.mjs";

const NOW = Date.UTC(2026, 11, 24, 12, 0, 0);
const H = 3_600_000;
const iso = (ms) => new Date(ms).toISOString();
// A clear 30 hours ago; in the last 6 hours only readings and two hot spells (5 hours joined: 18000 seconds).
const LINES = [
	{ at: iso(NOW - 30 * H), act: { act: "remove", subject: "folder", rule: "test-folders", target: "/w/a", done: true, freedBytes: 2e9, maker: { company: "Co", source: "s/a" } } },
	{ at: iso(NOW - 5 * H), self: { rssMb: 40 } },
	{ at: iso(NOW - 2 * H), memorySpell: { start: iso(NOW - 7 * H), end: iso(NOW - 2 * H) } },
	{ at: iso(NOW - 1 * H), cpuSpell: { start: iso(NOW - 3.5 * H), end: iso(NOW - 1 * H) } },
];
const folder = (lines) => {
	const dir = mkdtempSync(join(tmpdir(), "help-empty-"));
	writeFileSync(join(dir, "engine.log"), `${lines.map((l) => JSON.stringify(l)).join("\n")}\n`);
	return dir;
};

test("help check: a window with no clear writes 5 lines with ok true and the numbers", () => {
	const dir = folder(LINES);
	const written = checkHelp(dir, { now: NOW, window: "6h" });
	assert.equal(written.length, 5);
	assert.ok(written.every((l) => l.ok === true), JSON.stringify(written));
	assert.equal(readResults(dir).filter((r) => r.check === "help" && r.ok).length, 5);
	const hot = written.find((l) => l.case === "hot-time");
	assert.equal(hot.plain, 18000);
	assert.equal(hot.panel, 18000);
	for (const l of written.filter((x) => x.case !== "hot-time")) {
		assert.equal(l.reason, "none in window", l.case);
		assert.equal(l.plain, null);
		assert.equal(l.panel, null);
	}
});

test("help check: one side empty, or no act in the log at all, stays false", () => {
	// no act anywhere: nothing proves the empty window
	const none = compareHelp({ dir: folder(LINES.slice(1)), now: NOW, window: "6h" });
	assert.ok(none.filter((r) => r.case !== "hot-time").every((r) => r.ok === false));
	// a clear in the window that the panel and the plain sum both see agrees; a window the plain sum reads as empty while the panel is not does not
	const withClear = compareHelp({ dir: folder([...LINES, { at: iso(NOW - 3 * H), act: { act: "remove", subject: "folder", rule: "r", target: "/w/b", done: true, freedBytes: 1e9 } }]), now: NOW, window: "6h" });
	assert.equal(withClear.find((r) => r.case === "space").plain, 1e9);
	assert.equal(withClear.find((r) => r.case === "space").ok, true);
	assert.equal(withClear.find((r) => r.case === "space").reason, undefined);
});
