import { test } from "node:test";
import assert from "node:assert/strict";
import { short, readNumbers, NOT_ENOUGH } from "../site/numbers.mjs";

test("short numbers use k and m", () => {
	assert.equal(short(0), "0");
	assert.equal(short(987), "987");
	assert.equal(short(1200), "1.2k");
	assert.equal(short(45700), "45.7k");
	assert.equal(short(1300000), "1.3m");
	assert.equal(short(12000), "12k");
	assert.equal(short(2500000000), "2500m");
});

test("a missing file or a no-data file gives no numbers, never 0", () => {
	for (const file of [null, undefined, { status: "no data yet" }, "x", { status: "ok" }]) {
		const n = readNumbers(file);
		for (const v of Object.values(n)) assert.equal(v, NOT_ENOUGH);
	}
});

test("a file with data shows its totals and leaves unread numbers as not enough data", () => {
	const n = readNumbers({ status: "ok", installs_sending: 1200, active_installs: 300, usage: { runs: 45700 }, adoption: {}, impact: { agents_run: 1300000, gb_saved: 0 } });
	assert.equal(n.installs, "1.2k");
	assert.equal(n.active, "300");
	assert.equal(n.runs, "45.7k");
	assert.equal(n.agents, "1.3m");
	assert.equal(n.gb, "0");
	assert.equal(n.spells, NOT_ENOUGH);
	assert.equal(n.fleet, NOT_ENOUGH);
	assert.equal(n.users, NOT_ENOUGH);
});

test("a bad value counts as unread", () => {
	const n = readNumbers({ status: "ok", usage: { runs: -3 }, impact: { agents_run: "7", gb_saved: null } });
	assert.equal(n.runs, NOT_ENOUGH);
	assert.equal(n.agents, NOT_ENOUGH);
	assert.equal(n.gb, NOT_ENOUGH);
});

test("a file in the documented shape fills each number it holds", () => {
	const n = readNumbers({
		version: "1.0", product: "swarmjanitor", status: "ok", window_days: 30, installs_sending: 96, active_installs: 70,
		usage: { daily_reports: 2100, engine_starts: 340, runs: 182000 }, adoption: { installs_reporting: 96, unique_users: 140 },
		impact: { agents_run: 6400, hot_spells_ended: 915 },
	});
	assert.deepEqual(n, { gb: NOT_ENOUGH, agents: "6.4k", spells: "915", fleet: NOT_ENOUGH, installs: "96", active: "70", users: "140", runs: "182k" });
});
