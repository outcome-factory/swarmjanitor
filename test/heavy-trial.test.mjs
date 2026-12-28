// The 10-minute heavy-command trial: a planted runaway is ended by the real rule and the second command, which lacks one
// condition, is kept. The trial's process list holds only the two planted commands and what is above them.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { readdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { test } from "node:test";
import { HEAVY_EVERY_MS, VARIANTS, createHeavyTrial, runHeavyTrial } from "../src/heavy-trial.mjs";
import { readProcesses } from "../src/proc.mjs";
import { viewOf } from "./_lib/virama-world.mjs";
import rule from "../src/rules/runaway-agent-command.mjs";

const leftover = () => readdirSync(tmpdir()).filter((n) => n.startsWith("heavy-trial-"));
const view = (marks = {}, on = true) => () => viewOf(rule, marks, on);

for (const variant of VARIANTS) {
	test(`heavy trial (${variant.name}): the runaway is ended, the second command is kept, and both are removed`, async () => {
		const seen = [];
		const line = await runHeavyTrial({ view: view(), variant, readProcesses: async () => (seen.push(await readProcesses()), seen.at(-1)) });
		assert.equal(line.error, undefined);
		assert.equal(line.ended, true);
		assert.equal(line.keptAlive, true);
		assert.equal(line.missing, variant.missing);
		assert.ok(line.sec >= 0 && line.sec < 15, `ended within seconds: ${line.sec}`);
		assert.deepEqual(leftover(), []);
	});
}

test("heavy trial: a runaway that lives is logged as not ended", async () => {
	const line = await runHeavyTrial({ view: view({}, false), variant: VARIANTS[0] });
	assert.equal(line.ended, false);
	assert.equal(line.keptAlive, true);
	assert.equal(line.sec, null);
});

test("heavy trial: a second command that is ended is logged as not kept", async () => {
	// With the share mark at 5 percent the second command (10 percent) meets every condition too.
	const line = await runHeavyTrial({ view: view({ sharePercent: 5 }), variant: VARIANTS[0] });
	assert.equal(line.ended, true);
	assert.equal(line.keptAlive, false);
});

test("heavy trial: no process but the two planted ones is ever a candidate", async () => {
	const lists = [];
	const spy = { ...rule, find: (ctx, marks) => (lists.push(ctx.processes), rule.find(ctx, marks)) };
	const stranger = { pid: 999999, ppid: 1, stat: "S", cpu: 0, rssKb: 900000, started: 0, startKey: "x", command: "node /srv/real-runaway.mjs", uid: process.getuid() };
	const real = await readProcesses();
	assert.ok(real.length > 5, "the machine runs more processes than the trial's list");
	const line = await runHeavyTrial({ view: () => viewOf(spy), variant: VARIANTS[0], readProcesses: async () => [...(await readProcesses()), stranger] });
	assert.equal(line.ended, true);
	assert.equal(lists.length, 1);
	const planted = lists[0];
	assert.ok(planted.length <= 5, `only the planted commands, their shells and the session: ${planted.length}`);
	assert.equal(planted.some((p) => p.pid === stranger.pid), false);
	assert.equal(planted.filter((p) => p.command.startsWith(process.execPath)).length, 2, "the two commands");
});

test("heavy trial: the clock runs one every 10 minutes, rotates the missing condition and logs one line each", async () => {
	let t = 1_000_000;
	const lines = [];
	const trial = createHeavyTrial({ log: (o) => lines.push(o), view: view(), now: () => t });
	assert.equal(trial.tick(), true);
	assert.equal(trial.tick(), false, "not twice in a row");
	await trial.run();
	t += HEAVY_EVERY_MS - 1;
	assert.equal(trial.tick(), false);
	t += 1;
	assert.equal(trial.tick(), true);
	await trial.run();
	assert.deepEqual(lines.map((l) => l.heavyTrial.missing), [VARIANTS[0].missing, VARIANTS[1].missing]);
	assert.deepEqual(Object.keys(lines[0].heavyTrial), ["ended", "keptAlive", "sec", "missing"]);
});

test("heavy trial: one trial costs the engine little CPU and reads the process table at most 3 times", async () => {
	let reads = 0;
	const cpu0 = process.cpuUsage();
	for (const variant of VARIANTS) {
		reads = 0;
		const line = await runHeavyTrial({ view: view(), variant, readProcesses: async () => (reads++, readProcesses()) });
		assert.equal(line.ended, true);
		assert.ok(reads <= 3, `${variant.name}: process table read ${reads} times`);
	}
	const { user, system } = process.cpuUsage(cpu0);
	// Three trials in well under a second of CPU: at one trial in 10 minutes that is far below 0.1 percent of one core.
	assert.ok((user + system) / 1000 < 1000, `three trials used ${(user + system) / 1000} ms of CPU`);
});

test("heavy trial: a failing verdict notifies once for each new failure", async () => {
	const lines = [{ ended: true, keptAlive: false }, { ended: true, keptAlive: false }, { ended: true, keptAlive: true }, { error: "x" }];
	const sent = [];
	const trial = createHeavyTrial({ view: view(), notify: (n) => sent.push(n), trial: async () => lines.shift() });
	for (let i = 0; i < 4; i++) await trial.run();
	assert.equal(sent.length, 2, "once for the first failure, none while it repeats, once for the next");
	assert.match(sent[0].body, /must be kept/);
});
