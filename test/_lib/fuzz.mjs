/**
 * test/_lib/fuzz.mjs — made-up processes and folders for the two engines. Each random case is a recorded case
 * (test/cases/*.json) with its world changed by a seeded random: other process ids, ages, states, owners, heat, open files and
 * commands for a process case; ages, open files and live ids for a folder case. The Node engine judges it
 * (`judgeCase`), and the case, with that verdict as its `expect`, is written in the form `rust/tests/cases.rs` and
 * `rust/tests/folder_cases.rs` read when `SJ_CASES_DIR` names the folder. A verdict that differs between the engines is a
 * failing case there, named by its id.
 */

import { judgeCase, loadCases } from "./cases.mjs";

/** A small seeded generator (mulberry32): the same seed gives the same cases. */
export function seeded(seed) {
	let a = seed >>> 0;
	return () => {
		a = (a + 0x6d2b79f5) >>> 0;
		let t = a;
		t = Math.imul(t ^ (t >>> 15), t | 1);
		t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
		return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
	};
}

const AGES = [0, 1, 4, 5, 9, 10, 11, 29, 30, 31, 59, 60, 61, 119, 120, 121, 599, 1440, 4321, 10_000];
const DAYS = [0, 1, 2, 6, 7, 8, 13, 14, 15, 29, 30, 31, 59, 60, 61, 89, 90, 91, 180, 400];
const STATES = ["S", "R", "T", "S+", "R+", "Ss", "U"];
const WORDS = ["--flag", "-v", "extra", "/tmp/x y", "--user-data-dir=/tmp/other", "--port=0", "é"];

const pick = (rnd, list) => list[Math.floor(rnd() * list.length)];
const chance = (rnd, p) => rnd() < p;
const remapKeys = (obj, map) => (obj ? Object.fromEntries(Object.entries(obj).map(([k, v]) => [map.get(Number(k)) ?? k, v])) : obj);

/** A process case with the world changed: every id is another id, and ages, states, owners, heat and commands vary. */
function mutateProcess(c, rnd, n) {
	const base = 1000 + Math.floor(rnd() * 50_000);
	const map = new Map(c.processes.map((p, i) => [p.pid, base + i * 7]));
	const m = (pid) => map.get(pid) ?? pid;
	const out = structuredClone(c);
	out.id = `${c.id} [fuzz ${n}]`;
	out.processes = c.processes.map((p) => {
		const q = { ...p, pid: m(p.pid), ppid: map.has(p.ppid) ? m(p.ppid) : chance(rnd, 0.9) ? p.ppid : 1 };
		if (chance(rnd, 0.6)) q.ageMinutes = pick(rnd, AGES);
		if (chance(rnd, 0.3)) q.state = pick(rnd, STATES);
		if (chance(rnd, 0.1)) q.other = !q.other;
		if (chance(rnd, 0.2)) q.command = `${q.command} ${pick(rnd, WORDS)}`;
		if (chance(rnd, 0.05)) q.command = q.command.replace(/\/[^/ ]+/, "/other");
		return q;
	});
	out.owners = remapKeys(c.owners, map);
	out.openFiles = remapKeys(c.openFiles, map);
	out.tcp = remapKeys(c.tcp, map);
	out.cwd = remapKeys(c.cwd, map);
	if (c.foreground) out.foreground = c.foreground.map(m);
	if (c.launchd) out.launchd = c.launchd.map(m);
	if (c.headless) out.headless = c.headless.map((h) => ({ ...h, pid: m(h.pid), ...(chance(rnd, 0.5) && h.wroteMinutesAgo !== undefined ? { wroteMinutesAgo: pick(rnd, AGES) } : {}) }));
	if (chance(rnd, 0.4)) out.heat = { cpuHot: chance(rnd, 0.5), memHot: chance(rnd, 0.5) };
	if (chance(rnd, 0.3)) out.quietMinutes = pick(rnd, AGES);
	// No two processes start in the same instant: the Node list gives whole seconds, so a tie of "the newest run" is a
	// difference of reading, tested apart (a tie is broken by list order here and may be by another order there).
	const seen = new Set();
	for (const p of out.processes) {
		let age = p.ageMinutes ?? 120;
		while (seen.has(age)) age += 0.001;
		seen.add(age);
		if (age !== (p.ageMinutes ?? 120)) p.ageMinutes = age;
	}
	for (const k of Object.keys(out)) if (out[k] === undefined) delete out[k];
	return { c: out, map };
}

/** A folder case with the ages, open files and live ids changed. */
function mutateFolder(c, rnd, n) {
	const out = structuredClone(c);
	out.id = `${c.id} [fuzz ${n}]`;
	out.tree = c.tree.map((e) => (e.ageDays !== undefined && chance(rnd, 0.5) ? { ...e, ageDays: pick(rnd, DAYS) } : e));
	if (out.openFiles && chance(rnd, 0.5)) out.openFiles = out.openFiles.filter(() => chance(rnd, 0.5));
	if (chance(rnd, 0.1)) out.lowSpace = !out.lowSpace;
	return out;
}

/**
 * `{ processes, folders }` random cases made from the recorded ones: `processCases` process cases and `folderCases`
 * folder cases (a folder case plants a tree, so it costs far more), each judged by the Node engine. Folder cases that plant
 * a git scene are left out: their trees are not made of names a random change keeps whole. Gives the cases and how many verdicts they hold.
 */
export async function makeCases({ seed = 1, processCases = 1000, folderCases = 20 } = {}) {
	const rnd = seeded(seed);
	const all = loadCases();
	const proc = all.filter((c) => !c.tree);
	const fold = all.filter((c) => c.tree && c.tree.every((e) => ["dir", "file", "link", undefined].includes(e.type)) && !c.registry && !c.sessions && !c.uv);
	const out = { processes: [], folders: [], verdicts: 0 };
	for (let i = 0; i < processCases; i++) {
		const { c } = mutateProcess(pick(rnd, proc), rnd, i);
		const got = await judgeCase(c);
		out.processes.push({ ...c, expect: got.expect, left: got.left });
		out.verdicts += got.expect.length + got.left.length;
	}
	for (let i = 0; i < folderCases; i++) {
		const c = mutateFolder(pick(rnd, fold), rnd, i);
		const got = await judgeCase(c);
		out.folders.push({ ...c, expect: got.expect, left: got.left });
		out.verdicts += got.expect.length + got.left.length;
	}
	return out;
}
