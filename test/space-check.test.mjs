// The "space-view" check: a view that agrees, one that does not, and one with too much unknown.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { resultsFile } from "../src/results.mjs";
import { spaceCheck, spaceHour, spaceReadings } from "../src/space-check.mjs";

const zero = () => ({ clearable: 0, backstop: 0, never: 0, kept: 0 });
const row = (agent, session, kind, path, bytes) => ({ agent, session, kind, counts: { ...zero(), kept: 1 }, sized: { ...zero(), kept: 1 }, bytes: { ...zero(), kept: bytes }, clearable: [], backstop: [], never: [], kept: [path] });
const sizes = { "/a/one": 600, "/a/two": 400 };
const measure = (p) => sizes[p] ?? null;

test("a view that agrees with the separate measure and knows its owners is ok", () => {
	const status = { rows: [row("desktop", "s1", "worktrees", "/a/one", 600), row("board", "s2", "scratch", "/a/two", 400)] };
	for (const r of spaceReadings(status, { measure })) assert.deepEqual([r.ok, r.unknownPct], [true, 0]);
});

test("a view whose total is more than 5 percent off the separate measure is not ok", () => {
	const status = { rows: [row("desktop", "s1", "worktrees", "/a/one", 600), row("board", "s2", "scratch", "/a/two", 300)] };
	for (const r of spaceReadings(status, { measure })) assert.equal(r.ok, false);
});

test("a view with more than 10 percent unknown is not ok, and only the unknown case shows it", () => {
	const status = { rows: [row(null, "s1", "worktrees", "/a/one", 600), row("board", null, "scratch", "/a/two", 400)] };
	const [agent, session, kind] = spaceReadings(status, { measure });
	assert.deepEqual([agent.ok, agent.unknownPct], [false, 60]);
	assert.deepEqual([session.ok, session.unknownPct], [false, 40]);
	assert.deepEqual([kind.ok, kind.unknownPct], [true, 0]);
});

test("a folder inside another listed folder is measured once, and an unreadable one fails the view", () => {
	const status = { rows: [row("a", "s", "k", "/a/one", 600), row("a", "s2", "k", "/a/one/inner", 0)] };
	assert.equal(spaceReadings(status, { measure: (p) => (p === "/a/one" ? 600 : 999) })[0].ok, true);
	assert.equal(spaceReadings(status, { measure: () => null })[0].ok, false);
});

test("spaceCheck adds one line for each view with the fields of the ticket and no path", () => {
	const dir = mkdtempSync(join(tmpdir(), "sj-space-"));
	spaceCheck({ dir, measure }); // no status file: a line still, and not ok
	const lines = readFileSync(resultsFile(dir), "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l));
	assert.deepEqual(lines.map((l) => l.case), ["agent", "session", "kind"]);
	for (const l of lines) assert.deepEqual(Object.keys(l).sort(), ["at", "case", "check", "ok", "unknownPct"]);
	assert.equal(lines[0].check, "space-view");
	assert.equal(lines[0].ok, false);
});

test("the hourly run writes the 3 lines, then skips inside the hour and runs again after it", () => {
	const dir = mkdtempSync(join(tmpdir(), "space-hour-"));
	const t0 = Date.parse("2026-12-28T10:00:00Z");
	const count = () => readFileSync(resultsFile(dir), "utf8").split("\n").filter(Boolean).length;
	assert.equal(spaceHour({ dir, now: t0, measure }).length, 3);
	assert.equal(count(), 3);
	assert.equal(spaceHour({ dir, now: t0 + 59 * 60_000, measure }), null);
	assert.equal(count(), 3);
	assert.equal(spaceHour({ dir, now: t0 + 61 * 60_000, measure }).length, 3);
	assert.equal(count(), 6);
});

// A status built by the walk's own code from session-scratch and worktrees folders, then read by the check.
import { statusRows } from "../src/status.mjs";

function walked(items) {
	const s = statusRows({ store: new Map(), sizes: new Map() });
	for (const [path, rule, bytes] of items) s.seen({ path, rule, id: rule === "session-scratch" ? path.split("/").pop() : undefined }, { keep: "in use", question: 3, bytes });
	return { rows: s.rows({ full: true }) };
}
const scratch = (n, bytes) => [`/tmp/claude-501/-proj/sess-${n}`, "session-scratch", bytes];
const trees = [["/h/repo/.claude/worktrees/wt-a", "worktrees", 300], ["/h/.outcome-factory/cell/scratch/worktrees/abc123", "worktrees", 200], ["/h/code/wt-b", "worktrees", 100]];

test("session-scratch and worktrees rows name an agent and a session, and the three readings pass", () => {
	const status = walked([scratch(1, 400), scratch(2, 500), ...trees]);
	const sizes = Object.fromEntries(status.rows.flatMap((r) => r.kept.map((p, i) => [p, r.bytes.kept])));
	for (const r of spaceReadings(status, { measure: (p) => sizes[p] ?? null })) assert.deepEqual([r.ok, r.unknownPct], [true, 0]);
	assert.deepEqual(status.rows.map((r) => r.agent).sort(), ["board", "claude", "claude", "desktop", "manual"]);
});

test("the readings fail when 11 percent of the bytes have no agent", () => {
	const status = walked([scratch(1, 890), ["/x/unruled-1", "plain-copies", 110]]);
	const sizes = { "/tmp/claude-501/-proj/sess-1": 890, "/x/unruled-1": 110 };
	const [agent, session] = spaceReadings(status, { measure: (p) => sizes[p] });
	assert.equal(agent.unknownPct, 11);
	assert.equal(agent.ok, false);
	assert.equal(session.ok, false);
});

test("a folder gone at measure time is 0 and leaves both sums, so the view still agrees", () => {
	const status = walked([scratch(1, 400), scratch(2, 500)]);
	const [agent, , kind] = spaceReadings(status, { measure: (p) => (p.endsWith("sess-2") ? 0 : 400) });
	assert.equal(kind.ok, true);
	assert.equal(agent.viewBytes, agent.measuredBytes);
	assert.equal(agent.viewBytes, 400);
});

test("big kinds with no owner reader name an agent and session, and a folder inside an unsized outer one leaves both sums", async () => {
	const { makerOf } = await import("../src/makers.mjs");
	for (const rule of ["no-rule-folder", "uv-cache-entries", "temp-clones", "private-tmp-folders", "temp-entries"]) {
		const m = makerOf({ path: "/tmp/x/one", rule }, { source: () => "unknown" });
		assert.deepEqual([m.agent, m.session], ["other tool", "other tool"]);
	}
	const big = (kind, path, bytes) => row("other tool", "other tool", kind, path, bytes);
	const outer = { ...big("worktrees", "/a/wt", 0), counts: { ...zero(), kept: 1 }, sized: zero() }; // not sized yet: row incomplete
	const status = { rows: [big("no-rule-folder", "/a/one", 600), big("uv-cache-entries", "/a/two", 400), outer, big("rebuildable-folders", "/a/wt/node_modules", 0)] };
	const m2 = (p) => ({ "/a/one": 600, "/a/two": 400, "/a/wt/node_modules": 204 }[p] ?? null);
	for (const r of spaceReadings(status, { measure: m2 })) assert.deepEqual([r.ok, r.unknownPct], [true, 0]);
});

test("shared kinds name the group shared, so rows of every big kind leave at most 10 percent unknown", async () => {
	const { makerOf } = await import("../src/makers.mjs");
	const kinds = ["chrome-copies", "rebuildable-folders", "playwright-browsers", "dev-caches"];
	for (const rule of kinds) {
		const m = makerOf({ path: "/tmp/x/one", rule }, { source: () => "unknown" });
		assert.deepEqual([m.agent, m.session], ["shared", "shared"], rule);
	}
	const rows = kinds.map((k, i) => row("shared", "shared", k, `/a/${k}`, 1000 * (i + 1)));
	rows.push(row("other tool", "other tool", "no-rule-folder", "/a/loose", 700), row(null, null, "worktrees", "/a/real-unknown", 100));
	const sizes2 = Object.fromEntries(rows.map((r) => [r.kept[0], Object.values(r.bytes).reduce((a, b) => a + b, 0)]));
	for (const r of spaceReadings({ rows }, { measure: (p) => sizes2[p] })) assert.deepEqual([r.ok, r.unknownPct <= 10], [true, true]);
});

test("a du size beats the walk's older count, so a row of changed and hard-linked folders agrees with du", () => {
	// Walk counts: a hard-linked cache counted low, a folder that has shrunk since counted high, a nested folder inside an outer one.
	const du = { "/c/cache": 3890, "/c/loose": 409, "/c/outer": 500 };
	const sizes = new Map(Object.entries(du));
	const s = statusRows({ store: new Map(), sizes });
	const items = [["/c/cache", "dev-caches", 1300], ["/c/loose", "no-rule-folder", 983], ["/c/outer", "rebuildable-folders", 500], ["/c/outer/inner", "rebuildable-folders", 90]];
	for (const [path, rule, bytes] of items) s.seen({ path, rule }, { keep: "in use", question: 3, bytes });
	const status = { rows: s.rows({ full: true }) };
	for (const r of spaceReadings(status, { measure: (p) => du[p] ?? 999 })) assert.equal(r.viewBytes, r.measuredBytes);
	assert.equal(spaceReadings(status, { measure: (p) => du[p] ?? 999 })[2].ok, true);
	assert.deepEqual(s.unsized(), []);
});

test("a folder with a walk count but no du size yet is listed for sizing", () => {
	const s = statusRows({ store: new Map(), sizes: new Map() });
	s.seen({ path: "/c/cache", rule: "dev-caches" }, { keep: "in use", question: 3, bytes: 1300 });
	assert.deepEqual(s.unsized(), ["/c/cache"]);
});

test("a folder that grows between the walk and the measure leaves the comparison and does not fail the views", () => {
	const status = { at: "2026-12-31T05:00:00Z", rows: [row("desktop", "s1", "worktrees", "/a/one", 600), row("board", "s2", "scratch", "/a/two", 400)] };
	const grown = (p) => (p === "/a/one" ? 5000 : sizes[p]);
	const touched = (p) => p === "/a/one";
	for (const r of spaceReadings(status, { measure: grown, touched })) assert.equal(r.ok, true);
	// the same growth with no change seen is a wrong size and fails
	for (const r of spaceReadings(status, { measure: grown, touched: () => false })) assert.equal(r.ok, false);
});

test("a failed check logs the view, both sizes and both times, and no path", () => {
	const dir = mkdtempSync(join(tmpdir(), "sj-space-log-"));
	const status = { at: "2026-12-31T05:00:00Z", rows: [row("desktop", "s1", "worktrees", "/a/one", 600)] };
	writeFileSync(join(dir, "status.json"), JSON.stringify(status));
	spaceCheck({ dir, measure: () => 5000, touched: () => false, now: () => Date.parse("2026-12-31T05:10:00Z") });
	const lines = readFileSync(join(dir, "space-check.log"), "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l));
	assert.deepEqual(lines.map((l) => l.view), ["agent", "session", "kind"]);
	assert.deepEqual([lines[0].viewBytes, lines[0].measuredBytes, lines[0].viewAt, lines[0].measuredAt], [600, 5000, "2026-12-31T05:00:00.000Z", "2026-12-31T05:10:00.000Z"]);
	assert.equal(JSON.stringify(lines).includes("/a/"), false);
});

test("a row of capped lists written by the light version is compared by its listed folders and names its owner", () => {
	const capped = { agent: "desktop", session: "s1", kind: "worktrees", bytesOf: "listed", counts: { ...zero(), kept: 1800 }, sized: { ...zero(), kept: 2 }, bytes: { ...zero(), kept: 1000 }, clearable: [], backstop: [], never: [], kept: ["/a/one", "/a/two"] };
	const readings = spaceReadings({ rows: [capped] }, { measure });
	for (const r of readings) assert.deepEqual([r.ok, r.unknownPct, r.viewBytes], [true, 0, 1000]);
	// A listed folder with no size leaves the row out, so nothing is compared.
	const open = { ...capped, sized: { ...zero(), kept: 1 } };
	assert.equal(spaceReadings({ rows: [open] }, { measure })[0].viewBytes, 0);
	// An empty session is unknown, and a row without the field still needs all its folders listed.
	const nameless = { ...capped, session: "" };
	assert.equal(spaceReadings({ rows: [nameless] }, { measure })[1].unknownPct, 100);
	assert.equal(spaceReadings({ rows: [{ ...capped, bytesOf: undefined }] }, { measure })[0].viewBytes, 0);
});

test("rows of the light version's shared and unnamed kinds name the same agent and session as the Node status, and the readings pass", async () => {
	const { makerOf, UNKNOWN } = await import("../src/makers.mjs");
	const kinds = JSON.parse(readFileSync(new URL("./fixtures/status-kinds-no-owner.json", import.meta.url), "utf8"));
	for (const k of kinds) {
		const m = makerOf({ path: k.path, rule: k.rule ?? k.kind }, { source: () => UNKNOWN });
		assert.deepEqual([k.agent, k.session], [m.agent === UNKNOWN ? null : m.agent, m.session === UNKNOWN ? null : m.session], k.kind);
	}
	const rows = kinds.map((k) => row(k.agent, k.session, k.kind, k.path, 1000));
	const sizes = Object.fromEntries(kinds.map((k) => [k.path, 1000]));
	const readings = spaceReadings({ rows }, { measure: (p) => sizes[p] });
	assert.equal(readings.length, 3);
	// plain-copies holds one twelfth and stays unknown, as in the Node status.
	for (const r of readings) assert.deepEqual([r.ok, r.unknownPct <= 10], [true, true]);
	const before = kinds.map((k) => row(null, null, k.kind, k.path, 1000));
	assert.equal(spaceReadings({ rows: before }, { measure: (p) => sizes[p] })[0].unknownPct, 100);
});
