// The scheduled run of "finds-finished": an hourly launchd job (settings.json `findsFinished`), a lock that skips an
// overlapping run, and no line for a run that fails or is cut short. launchctl is a fake against a made-up home folder.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { findsFinished, scheduled } from "../ops/finds-finished.mjs";
import { FINDS_FINISHED_LABEL, ensureFindsFinishedJob, findsFinishedAlarm, findsFinishedPlist } from "../src/finds-finished-job.mjs";
import { appendResult, resultsFile } from "../src/results.mjs";
import { setup } from "../src/setup.mjs";

const ROOT = fileURLToPath(new URL("..", import.meta.url));
const SCRIPT = join(ROOT, "bin", "swarmjanitor.mjs");
const NODE = "/opt/made-up/bin/node";
const noCargo = () => {
	throw Object.assign(new Error("cargo not found"), { code: "ENOCARGO" });
};
const rules = [{ name: "a" }, { name: "b" }];
const ok = async () => ({ finishedActed: true, keepStays: true });
const lines = (dir) => (existsSync(resultsFile(dir)) ? readFileSync(resultsFile(dir), "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l)) : []);
const fresh = () => mkdtempSync(join(tmpdir(), "sj-ffjob-"));

function home(settings) {
	const h = fresh();
	const dir = join(h, ".swarmjanitor");
	mkdirSync(dir, { recursive: true });
	if (settings) writeFileSync(join(dir, "settings.json"), JSON.stringify(settings));
	return { h, dir, plist: join(h, "Library", "LaunchAgents", `${FINDS_FINISHED_LABEL}.plist`) };
}
function fakeLaunchctl(loaded = new Set()) {
	const launchctl = (args) => {
		const [verb, target] = args;
		const label = verb === "bootstrap" ? basename(args[2], ".plist") : target.split("/").pop();
		if (verb === "print" || verb === "bootout") {
			if (!loaded.has(label)) throw new Error("not loaded");
			if (verb === "bootout") loaded.delete(label);
		} else if (verb === "bootstrap") loaded.add(label);
	};
	return { launchctl, loaded, uid: 501 };
}

test("finds-finished-schedule: setup loads an hourly low-priority job when settings hold findsFinished; a second run changes nothing", async () => {
	const { h, plist } = home({ autoUpdate: true, findsFinished: true });
	const lc = fakeLaunchctl();
	const first = await setup({ home: h, nodePath: NODE, scriptPath: SCRIPT, cargo: noCargo, ...lc });
	assert.ok(first.changes.includes(`loaded the job ${FINDS_FINISHED_LABEL}`), first.changes.join("\n"));
	const text = readFileSync(plist, "utf8");
	assert.match(text, /<key>StartInterval<\/key><integer>3600<\/integer>/);
	assert.match(text, /<key>Nice<\/key><integer>15<\/integer>/);
	assert.match(text, /<key>ProcessType<\/key><string>Background<\/string>/);
	assert.ok(text.includes(join(ROOT, "ops", "finds-finished.mjs")) && text.includes("--scheduled"));
	const second = await setup({ home: h, nodePath: NODE, scriptPath: SCRIPT, cargo: noCargo, ...lc });
	assert.deepEqual(second.changes, []);
});

test("finds-finished-schedule-off: no job without the setting, and a broken setting is a problem, never a half-written job", async () => {
	const off = home({ autoUpdate: true, findsFinished: false });
	const r = await setup({ home: off.h, nodePath: NODE, scriptPath: SCRIPT, cargo: noCargo, ...fakeLaunchctl() });
	assert.ok(!r.changes.some((c) => c.includes(FINDS_FINISHED_LABEL)));
	assert.equal(existsSync(off.plist), false);
	const bad = home({ findsFinished: "yes" });
	const b = await ensureFindsFinishedJob({ home: bad.h, root: ROOT, config: { error: "findsFinished: must be true" }, nodePath: NODE, ...fakeLaunchctl() });
	assert.ok(b.error);
	assert.equal(existsSync(bad.plist), false);
	assert.ok(findsFinishedPlist({ checkout: ROOT, node: NODE, logFile: "/x/log" }).includes("RunAtLoad"));
});

test("finds-finished-scheduled-run: a good run adds one line through the one writer", async () => {
	const dir = fresh();
	const r = await scheduled({ rules, dir, count: 100, check: ok });
	assert.equal(r.status, "done");
	assert.equal(lines(dir).length, 1);
	assert.equal(lines(dir)[0].check, "finds-finished");
	assert.equal(existsSync(join(dir, "finds-finished.lock")), false, "the lock is gone");
});

test("finds-finished-scheduled-skip: a run that finds a fresh lock is skipped and writes no line", async () => {
	const dir = fresh();
	let t = 1_000_000;
	writeFileSync(join(dir, "finds-finished.lock"), String(t));
	const r = await scheduled({ rules, dir, count: 100, check: ok, now: () => t + 60_000 });
	assert.equal(r.status, "skipped");
	assert.deepEqual(lines(dir), []);
	const stale = await scheduled({ rules, dir, count: 100, check: ok, now: () => t + 3 * 60 * 60_000 });
	assert.equal(stale.status, "done", "a lock older than the cap is a dead run's");
});

test("finds-finished-scheduled-fail: a run cut short by its time cap or one that cannot start writes no line, and frees the lock", async () => {
	const dir = fresh();
	let t = 0;
	const slow = async () => {
		t += 10 * 60_000;
		return { finishedActed: true, keepStays: true };
	};
	const cut = await scheduled({ rules, dir, count: 100, check: slow, now: () => t, maxMs: 30 * 60_000 });
	assert.equal(cut.status, "failed");
	assert.deepEqual(lines(dir), []);
	assert.equal(existsSync(join(dir, "finds-finished.lock")), false);
	const broken = await scheduled({ rules, dir, count: 100, check: ok, load: async () => { throw new Error("rules unreadable"); } });
	assert.equal(broken.status, "failed");
	assert.deepEqual(lines(dir), []);
	assert.equal((await findsFinished({ rules, dir, count: 100, check: ok })).ok, true, "the on-demand command still writes");
});

test("finds-finished-choice: with no setting the job is chosen only for a git checkout that holds the check; false turns it off, a bad value is an error", async () => {
	const { findsFinishedConfig, isCheckout } = await import("../src/finds-finished-job.mjs");
	const checkout = fresh();
	mkdirSync(join(checkout, "ops"), { recursive: true });
	mkdirSync(join(checkout, ".git"));
	writeFileSync(join(checkout, "ops", "finds-finished.mjs"), "");
	const copy = fresh(); // an installed copy with the file but no .git
	mkdirSync(join(copy, "ops"), { recursive: true });
	writeFileSync(join(copy, "ops", "finds-finished.mjs"), "");
	assert.equal(isCheckout(checkout), true);
	assert.equal(isCheckout(copy), false);
	const none = home().dir;
	assert.deepEqual(findsFinishedConfig(none, checkout), {});
	assert.equal(findsFinishedConfig(none, copy), null);
	assert.equal(findsFinishedConfig(none), null);
	assert.equal(findsFinishedConfig(home({ findsFinished: false }).dir, checkout), null);
	assert.deepEqual(findsFinishedConfig(home({ findsFinished: true }).dir, copy), {});
	assert.ok(findsFinishedConfig(home({ findsFinished: "yes" }).dir, checkout).error);
});

test("finds-finished-real-launchctl: a test that passes no launchctl stub fails loudly and boots nothing", async () => {
	const { h } = home({ findsFinished: true });
	await assert.rejects(setup({ home: h, nodePath: NODE, scriptPath: SCRIPT, cargo: noCargo }), /real launchctl is refused/);
	const { defaultLaunchctl } = await import("../src/platform/darwin.mjs");
	assert.throws(() => defaultLaunchctl(["print", "gui/501/x"]), { refused: true });
});

test("finds-finished-elsewhere: a loaded job from another plist path or program is loaded again from the real one", async () => {
	const { h, plist } = home({ findsFinished: true });
	const lc = fakeLaunchctl();
	await setup({ home: h, nodePath: NODE, scriptPath: SCRIPT, cargo: noCargo, ...lc });
	const calls = [];
	let said = `path = /tmp/swarmjanitor-tests-x/home-1/Library/LaunchAgents/x.plist\nprogram = /tmp/other/ops/finds-finished.mjs\n`;
	const launchctl = (args) => {
		calls.push(args[0]);
		if (args[0] === "print") return said;
		return lc.launchctl(args);
	};
	const root = ROOT.replace(/\/$/, "");
	const config = {};
	const r1 = await ensureFindsFinishedJob({ home: h, root, config, nodePath: NODE, launchctl, uid: 501 });
	assert.deepEqual(r1, { reloaded: true });
	assert.ok(calls.includes("bootout") && calls.includes("bootstrap"));
	said = `path = ${plist}\nprogram = ${join(root, "ops", "finds-finished.mjs")}\n`;
	calls.length = 0;
	assert.deepEqual(await ensureFindsFinishedJob({ home: h, root, config, nodePath: NODE, launchctl, uid: 501 }), {});
	assert.deepEqual(calls, ["print", "print"]);
});

test("finds-finished-alarm: a last exit other than 0, or a newest result over 2 hours old, gives an alarm text", () => {
	const { dir } = home();
	const now = Date.parse("2026-12-31T12:00:00Z");
	const ctl = (text) => () => text;
	const none = ctl("last exit code = 0\n");
	assert.equal(findsFinishedAlarm({ dir, launchctl: none, uid: 1, now }), null);
	assert.match(findsFinishedAlarm({ dir, launchctl: ctl("last exit code = 1\n"), uid: 1, now }), /exited with 1/);
	appendResult(dir, { check: "finds-finished", engine: "node", cleared: 1, missed: 0 }, { now: () => now - 3 * 3600_000 });
	assert.match(findsFinishedAlarm({ dir, launchctl: none, uid: 1, now }), /3 hours old/);
	appendResult(dir, { check: "finds-finished", engine: "node", cleared: 1, missed: 0 }, { now: () => now - 3600_000 });
	assert.equal(findsFinishedAlarm({ dir, launchctl: none, uid: 1, now }), null);
});
