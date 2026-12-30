import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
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

// Runs the block's page script on stand-ins built from the block's own markup, and gives what a reader sees.
let runs = 0;
async function page(file) {
	const html = readFileSync(new URL("../site/index.html", import.meta.url), "utf8").split("<!-- numbers -->")[1].split("<!-- /numbers -->")[0];
	const el = (tag = "") => {
		const classes = new Set((/class="([^"]*)"/.exec(tag)?.[1] ?? "").split(" "));
		return { hidden: / hidden\b/.test(tag), textContent: "", style: {}, dataset: {}, appendChild() {}, classList: { add: (c) => classes.add(c), remove: (c) => classes.delete(c), contains: (c) => classes.has(c), toggle: (c, on) => (on ? classes.add(c) : classes.delete(c)) } };
	};
	const lines = [...html.matchAll(/<li[^>]*>(?=[^<]*<b data-n="(\w+)")/g)].map((m) => [m[1], el(m[0])]);
	const line = Object.fromEntries(lines);
	const cells = [...html.matchAll(/<(?:b|span)[^>]*data-n="(\w+)"[^>]*>/g)].map((m) => ({ ...el(m[0]), dataset: { n: m[1], unit: /data-unit="([^"]*)"/.exec(m[0])?.[1] }, closest: () => line[m[1]] ?? null }));
	const parts = { ".na": el(), ".na-facts": el(/<ul class="facts na-facts"[^>]*>/.exec(html)[0]) };
	const sec = { querySelectorAll: () => cells, querySelector: (q) => parts[q] };
	const root = { dataset: {} };
	const ids = { numbers: sec, naBar: el(), naPose: el() };
	Object.assign(globalThis, { window: {}, matchMedia: () => ({ matches: true }), document: { documentElement: root, getElementById: (id) => ids[id], createElement: () => el() }, fetch: async () => ({ ok: !!file, json: async () => file }) });
	await import(`../site/numbers/numbers.js?run=${++runs}`);
	await new Promise((r) => setImmediate(r));
	const listed = parts[".na-facts"].hidden ? [] : lines.filter(([, li]) => !li.hidden);
	const cards = cells.filter((c) => !line[c.dataset.n] && !c.classList.contains("nd"));
	const words = Object.fromEntries([...cards, ...cells.filter((c) => listed.some(([k]) => k === c.dataset.n))].map((c) => [c.dataset.n, c.textContent]));
	const boxSays = root.dataset.state === "empty" ? html.split(NOT_ENOUGH).length - 1 : 0;
	return { words, state: root.dataset.state, said: boxSays + cells.filter((c) => c.textContent === NOT_ENOUGH).length, rightmost: listed.find(([, li]) => li.classList.contains("na-reach"))?.[0] };
}

test("page with no data: the words show once, in the headline box; no number", async () => {
	for (const file of [null, { status: "no data yet" }]) {
		assert.deepEqual(await page(file), { words: {}, state: "empty", said: 1, rightmost: undefined });
	}
});

test("page with part data: each number present shows, a missing one is hidden with its label", async () => {
	const some = await page({ status: "ok", active_installs: 70, usage: { runs: 1200 }, impact: { gb_saved: 7350, hot_spells_ended: 915 } });
	assert.deepEqual(some, { words: { gb: "7.4k GB", spells: "915", runs: "1.2k", active: "70" }, state: "ready", said: 0, rightmost: "active" });
	const noHeadline = await page({ status: "ok", impact: { agents_run: 6400 } });
	assert.deepEqual(noHeadline, { words: { agents: "6.4k" }, state: "empty", said: 1, rightmost: undefined });
});

test("the bottom row puts each number before its label; the fleet number ends in a plain 'agents' label", () => {
	const html = readFileSync(new URL("../site/index.html", import.meta.url), "utf8").split('<ul class="facts na-facts"')[1].split("</ul>")[0];
	const rows = [...html.matchAll(/<li[^>]*>(.*?)<\/li>/g)].map((m) => m[1]);
	const read = (row) => /^(.*?)<b data-n="(\w+)"[^>]*><\/b>(.*)$/.exec(row).slice(1);
	assert.deepEqual(rows.map(read), [
		["", "runs", "runs"],
		["biggest fleet", "fleet", "agents"],
		["", "installs", "installs"],
		["", "active", "active this week"],
		["", "users", "users"],
	]);
	assert.ok(!/data-unit/.test(html), "'agents' is label text, not the bold number style");
});
