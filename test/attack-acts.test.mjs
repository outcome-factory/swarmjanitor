// Attacks on the acts of the Node engine, in a test folder with planted things only: each tries to make the engine end
// a process or remove a folder it must keep, and each ends in a keep. rust/tests/attack_acts.rs makes the same cases
// against the Rust engine.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { endProcess, folderPrint, holdProcess, removeFolder } from "../src/act.mjs";
import { LEASE_FILE, readEngine, withEngineLease } from "../src/engine-switch.mjs";

const scratch = () => mkdtempSync(join(tmpdir(), "attack-"));
const go = () => ({});

/** A process list read from a script: the n-th read gives the n-th answer, the last one repeats. */
function scripted(lists) {
	const sent = [];
	let reads = 0;
	return {
		sent,
		reads: () => reads,
		processes: async () => {
			const at = Math.min(reads++, lists.length - 1);
			const l = lists[at];
			if (l instanceof Error) throw l;
			return l;
		},
		kill: (pid, sig) => sent.push(`${sig} ${pid}`),
		sleep: async () => {},
	};
}

test("attack: an id used again after the stop is never force-ended", async () => {
	const w = scripted([[{ pid: 500, startKey: "1000" }], [{ pid: 500, startKey: "9000" }]]);
	assert.deepEqual(await endProcess({ pid: 500, startKey: "1000" }, w), { ended: "stopped" });
	assert.deepEqual(w.sent, ["SIGTERM 500"]);
});

test("attack: a process list that fails or is cut off ends nothing", async () => {
	for (const lists of [[null], [undefined], [[{ pid: 8, startKey: "1" }]], [[]]]) {
		const w = scripted(lists);
		const r = await endProcess({ pid: 7, startKey: "1" }, w);
		assert.equal(r.ended, false);
		assert.deepEqual(w.sent, []);
	}
	// A list that throws is no yes either: the act throws and nothing is sent.
	const w = scripted([new Error("ps failed")]);
	await assert.rejects(endProcess({ pid: 7, startKey: "1" }, w));
	assert.deepEqual(w.sent, []);
	// Fails after the stop: the force-end is not sent.
	const late = scripted([[{ pid: 7, startKey: "1" }], null]);
	await endProcess({ pid: 7, startKey: "1" }, late);
	assert.deepEqual(late.sent, ["SIGTERM 7"]);
	for (const how of ["pause", "slow", "lower", "resume"]) {
		const h = scripted([null]);
		const r = await holdProcess({ pid: 7, startKey: "1" }, how, { processes: h.processes, kill: h.kill, priority: async () => h.sent.push("prio"), alive: () => true });
		assert.equal(r.held, false, how);
		assert.deepEqual(h.sent, [], how);
	}
});

test("attack: a clock set forward, or a Mac that sleeps, does not cut the wait before the force-end", async () => {
	const w = scripted([[{ pid: 7, startKey: "1" }]]);
	let clock = 0;
	// The wall clock jumps an hour at each poll; the grace is still the full count of polls.
	const r = await endProcess({ pid: 7, startKey: "1" }, { ...w, now: () => (clock += 3_600_000), sleep: async () => {} });
	assert.deepEqual(r, { ended: "forced" });
	assert.equal(w.reads() - 1, 10_000 / 250);
});

test("attack: a folder that turns into a link, or is made again, is never removed", async () => {
	const d = scratch();
	const outside = join(d, "precious");
	mkdirSync(outside);
	writeFileSync(join(outside, "f"), "keep me");
	const folder = join(d, "work");
	mkdirSync(folder);
	const judged = folderPrint(folder);
	rmSync(folder, { recursive: true });
	symlinkSync(outside, folder);
	let removed = 0;
	const r = await removeFolder({ path: folder, check: go }, judged, { remove: async () => void removed++ });
	assert.equal(r.removed, false);
	assert.equal(removed, 0);
	assert.equal(readFileSync(join(outside, "f"), "utf8"), "keep me");
});

test("attack: a link out of the folder is removed as a link and its target stays", async () => {
	const d = scratch();
	const outside = join(d, "precious");
	mkdirSync(outside);
	writeFileSync(join(outside, "f"), "keep me");
	const folder = join(d, "work");
	mkdirSync(join(folder, "sub"), { recursive: true });
	symlinkSync(outside, join(folder, "sub", "out"));
	const r = await removeFolder({ path: folder, check: go }, folderPrint(folder));
	assert.equal(r.removed, true);
	assert.equal(existsSync(folder), false);
	assert.equal(readFileSync(join(outside, "f"), "utf8"), "keep me");
});

test("attack: a name with a NUL or odd characters is kept, never acted on", async () => {
	for (const path of ["/tmp/job-\0x", "", "�"]) {
		let removed = 0;
		const r = await removeFolder({ path, check: go }, "1:2:3", { remove: async () => void removed++ });
		assert.equal(r.removed, false, JSON.stringify(path));
		assert.equal(removed, 0);
	}
});

test("attack: a mount point is kept", async () => {
	let removed = 0;
	const r = await removeFolder({ path: "/dev", check: go }, folderPrint("/dev"), { remove: async () => void removed++ });
	assert.equal(r.removed, false);
	assert.match(r.why, /mount point/);
	assert.equal(removed, 0);
	assert.equal((await removeFolder({ path: "/", check: go }, folderPrint("/"), { remove: async () => void removed++ })).removed, false);
	assert.equal(removed, 0);
});

test("attack: a folder that is in use, gains a file or whose check fails is kept", async () => {
	const d = scratch();
	const folder = join(d, "work");
	mkdirSync(folder);
	const judged = folderPrint(folder);
	const keep = async (check) => (await removeFolder({ path: folder, check }, judged, { remove: async () => assert.fail("removed") }));
	assert.equal((await keep(() => "kept: a process has it open")).removed, false);
	assert.equal((await keep(() => ({ keep: "kept: unsaved work" }))).removed, false);
	const gain = await keep(() => (writeFileSync(join(folder, "unsaved.txt"), "work"), {}));
	assert.equal(gain.removed, false);
	assert.match(gain.why, /changed/);
	for (const check of [() => { throw new Error("git failed"); }, async () => { throw new Error("session records cut off"); }]) {
		const r = await removeFolder({ path: folder, check }, folderPrint(folder), { remove: async () => assert.fail("removed") });
		assert.equal(r.removed, false);
	}
	assert.ok(existsSync(join(folder, "unsaved.txt")));
});

test("attack: a clock set back changes the print and keeps the folder", async () => {
	const d = scratch();
	const folder = join(d, "work");
	mkdirSync(folder);
	const judged = folderPrint(folder);
	utimesSync(folder, new Date(86_400_000), new Date(86_400_000));
	const r = await removeFolder({ path: folder, check: go }, judged, { remove: async () => assert.fail("removed") });
	assert.equal(r.removed, false);
	assert.ok(existsSync(folder));
});

test("attack: a full disk or a crash in the middle of a removal leaves a folder no later act trusts", async () => {
	const d = scratch();
	const folder = join(d, "work");
	mkdirSync(join(folder, "a"), { recursive: true });
	mkdirSync(join(folder, "b"));
	writeFileSync(join(folder, "b", "f"), "x");
	const judged = folderPrint(folder);
	await assert.rejects(removeFolder({ path: folder, check: go }, judged, { remove: async (p) => { rmSync(join(p, "a"), { recursive: true }); throw Object.assign(new Error("no space"), { code: "ENOSPC" }); } }));
	assert.ok(existsSync(join(folder, "b", "f")));
	const r = await removeFolder({ path: folder, check: go }, judged, { remove: async () => assert.fail("removed") });
	assert.equal(r.removed, false);
	assert.ok(existsSync(join(folder, "b", "f")));
});

test("attack: a broken settings file, or one of the other engine, lets no Node act run", async () => {
	for (const text of ["", '{"engine":"nod', '{"engine":"Rust"}', '{"engine":1}', '["rust"]', '{"engine":"rust"}', '{"x":{"engine":"node"}}']) {
		const d = scratch();
		writeFileSync(join(d, "settings.json"), text);
		let ran = 0;
		const engine = readEngine(d);
		const out = await withEngineLease(d, "node", async () => void ran++, { waitMs: 30, sleep: async () => {} }).catch(() => "refused");
		if (engine === "rust") assert.equal(ran, 0, text);
		else assert.equal(ran, 1, text);
		void out;
	}
	// A settings file that is a folder, and none at all, mean the default, rust: the Node engine acts under neither.
	const d = scratch();
	mkdirSync(join(d, "settings.json"));
	assert.equal(readEngine(d), "rust");
});

test("attack: two engines started at once never act together", async () => {
	const d = scratch();
	writeFileSync(join(d, "settings.json"), '{"engine":"node"}');
	writeFileSync(join(d, LEASE_FILE), `${process.pid}\n`);
	let ran = 0;
	await withEngineLease(d, "node", async () => void ran++, { waitMs: 50 }).catch(() => {});
	assert.equal(ran, 0, "a live holder keeps the lease");
	rmSync(join(d, LEASE_FILE));
	let inside = 0;
	let worst = 0;
	await Promise.all(Array.from({ length: 6 }, () => withEngineLease(d, "node", async () => { worst = Math.max(worst, ++inside); await new Promise((r) => setTimeout(r, 15)); inside--; }, { waitMs: 20_000 })));
	assert.equal(worst, 1);
	assert.equal(existsSync(join(d, LEASE_FILE)), false);
});
