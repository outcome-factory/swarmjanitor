// The engine runs `scoreHour` each hour (src/daemon.mjs); `node ops/score-check.mjs [--dir <settings folder>] [--hours <n>]`: works out the 11 scorecard numbers for the last hours
// straight from the engine log and the last walk, asks the app's scorecard for the same hours, and adds one line for each
// number to results.jsonl: `{"at","check":"score","case":"<number>","ok":<true or false>,"reason":"<why>"}`. A number that is empty (null) in the
// app or in this script is false. The rules of each number are in docs/api/scorecard.md. This file shares no code with
// src/after.mjs on purpose: two ways of reading one log must agree.
import { homedir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { createApi } from "./api.mjs";
import { jsonlLog } from "./jsonl-log.mjs";
import { label } from "./names.mjs";
import { readJson } from "./state-file.mjs";
import { appendResult, readResults } from "./results.mjs";

const MIN = 60_000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;
export const CASES = ["right", "wrong", "missed", "left-alone", "disk-freed", "memory-used", "processor-used", "memory-cleared", "programs-stopped", "processor-recovered", "hot-times"];
// The scorecard's own name for each case.
export const FIELD = { right: "right", wrong: "wrong", missed: "missed", "left-alone": "unclassifiedGb", "disk-freed": "diskFreedBytes", "memory-used": "ownMemoryMb", "processor-used": "ownCpuPct", "memory-cleared": "memoryFreedMb", "programs-stopped": "processesStopped", "processor-recovered": "cpuFreed", "hot-times": "hotTimes" };

const sum = (xs) => xs.reduce((n, x) => n + (Number.isFinite(x) ? x : 0), 0);
const round = (x, k) => Math.round(x * 10 ** k) / 10 ** k;

/** The 11 numbers for [from, to), read from the log lines and the status file. A number the log cannot give is null. */
function numbersFromLog(lines, status, from, to) {
	const at = (l) => Date.parse(l.at);
	const times = lines.map(at).filter(Number.isFinite);
	const none = Object.fromEntries(CASES.map((c) => [c, null]));
	// A loop, not Math.min(...times): a spread of 500,000 times overflows the call stack.
	let first = Infinity;
	let last = -Infinity;
	for (const t of times) {
		if (t < first) first = t;
		if (t > last) last = t;
	}
	if (!times.length || first >= to || last < from) return none;
	const inside = lines.filter((l) => at(l) >= from && at(l) < to);
	const doneActs = (list) => list.filter((l) => l.act?.done);
	const cleared = (l) => l.act.act === "remove" || l.act.act === "end";
	const procName = (a) => `${a.rule}:${String(a.target).replace(/^\d+\s*/, "")}`;
	const key = (a) => (a.subject === "process" ? `p:${procName(a)}` : `f:${a.target}`);
	// A thing came back when the same folder or the same rule and program is cleared again within a day.
	const all = doneActs(lines).filter(cleared).sort((a, b) => at(a) - at(b));
	// The cleared lines of each folder or program, oldest first, so a line looks only at the later ones of its own key (the whole list for each line cost 17 s of CPU in an hour line).
	const byKey = new Map();
	for (const l of all) {
		const k = key(l.act);
		if (byKey.has(k)) byKey.get(k).push(l);
		else byKey.set(k, [l]);
	}
	const place = new Map();
	for (const list of byKey.values()) list.forEach((l, i) => place.set(l, i));
	const comesBack = (l) => {
		const list = byKey.get(key(l.act));
		for (let i = place.get(l) + 1; i < list.length; i++) if (at(list[i]) - at(l) <= DAY) return true;
		return false;
	};
	// The engine names the respawned command in full; the ended program's target holds its short name.
	const respawn = lines.filter((l) => l.relief === "respawning" && typeof l.name === "string").map((l) => ({ name: label(l.name), at: at(l) }));
	const respawned = (l) => {
		const name = String(l.act.target).replace(/^\d+\s*\((.*)\)$/, "$1");
		return respawn.some((r) => r.name === name && r.at >= at(l) && r.at - at(l) <= 10 * MIN);
	};
	const mine = doneActs(inside);
	const removes = mine.filter((l) => l.act.act === "remove");
	const ends = new Map();
	// One program ended more than once is one program, judged by its last end in the window.
	for (const l of mine.filter((x) => x.act.act === "end")) ends.set(l.act.target, l);
	const stayed = (l) => !comesBack(l) && !(l.act.act === "end" && respawned(l));
	const right = [...removes, ...ends.values()].filter(stayed);
	// A spell both engines saw is one spell: of two of one kind with the start and the end within 2 seconds, count one.
	const spells = ["memorySpell", "cpuSpell"].flatMap((k) => {
		const kept = [];
		const found = lines.map((l) => l[k]).filter(Boolean).filter((s) => Date.parse(s.start) < to && Date.parse(s.end) >= from).sort((a, b) => Date.parse(a.start) - Date.parse(b.start));
		for (const s of found) if (!kept.some((o) => Math.abs(Date.parse(o.start) - Date.parse(s.start)) <= 2000 && Math.abs(Date.parse(o.end) - Date.parse(s.end)) <= 2000)) kept.push(s);
		return kept;
	});
	const selfLines = inside.filter((l) => l.self);
	const self = (selfLines.some((l) => l.engine === "rust") ? selfLines.filter((l) => l.engine === "rust") : selfLines).map((l) => l.self);
	// The same window and statistic as the outside check: the median of the self lines in the window.
	const mids = (xs) => {
		const v = xs.filter(Number.isFinite).sort((a, b) => a - b);
		return v.length ? (v.length % 2 ? v[(v.length - 1) / 2] : (v[v.length / 2 - 1] + v[v.length / 2]) / 2) : null;
	};
	const memMid = mids(self.map((s) => s.rssMb));
	const cpuMid = mids(self.map((s) => s.cpuPct));
	const rows = status?.rows ?? [];
	const walked = Date.parse(status?.at) >= from && Date.parse(status?.at) <= to;
	const left = rows.flatMap((r) => ["kept", "never", "backstop"].map((s) => [r.bytes?.[s], r.sized?.[s], Array.isArray(r[s]) ? r[s].length : r.counts?.[s]]));
	// Only a walk that sized every left-alone folder gives the number; a sum over the sized ones is a floor.
	const allSized = sum(left.map((x) => x[1])) >= sum(left.map((x) => x[2]));
	return {
		right: right.length,
		wrong: removes.length + ends.size - right.length,
		missed: walked ? sum(rows.map((r) => r.counts?.clearable)) : null,
		"left-alone": walked && allSized && sum(left.map((x) => x[1])) ? round(sum(left.map((x) => x[0])) / 1e9, 2) : null,
		"disk-freed": sum(right.filter((l) => l.act.act === "remove").map((l) => l.act.freedBytes)),
		"memory-used": memMid,
		"processor-used": cpuMid === null ? null : round(cpuMid, 2),
		"memory-cleared": sum(right.filter((l) => l.act.act === "end").map((l) => l.act.freedMb)),
		"programs-stopped": ends.size,
		"processor-recovered": round(sum(right.filter((l) => l.act.act === "end").map((l) => l.act.freedCpuPct)), 1),
		"hot-times": spells.length,
	};
}

/** Why a line is true or false, in a few words: `same`, `app empty`, `script empty`, `both empty`, or `differ app=<a> script=<s>`. */
export function reasonOf(a, s, ok) {
	const empty = (x) => x === null || x === undefined;
	if (ok) return "same";
	if (empty(a) && empty(s)) return "both empty";
	if (empty(a)) return "app empty";
	if (empty(s)) return "script empty";
	return `differ app=${a} script=${s}`;
}

/**
 * Compares the script's numbers with the app's for the last `hours` and adds the 11 lines. Gives `{ lines, app, script }`.
 * The app's window is the 6 hours, day, week or month that holds `hours` exactly; any other `hours` is refused.
 */
export function scoreCheck({ dir, hours = 6, now = Date.now(), state = () => ({}) }) {
	const window = { 6: "6h", 24: "1d", 168: "1w", 720: "1mo" }[hours];
	if (!window) throw new Error("--hours is 6, 24, 168 or 720");
	// The app reads its minute floor of now; so does the script.
	const to = Math.floor(now / MIN) * MIN;
	const api = createApi({ dir, state, now: () => to });
	const app = api.answer("/v1/scorecard", new URLSearchParams()).body.windows.find((w) => w.window === window).numbers;
	// The Node log, and the act and spell lines of the Rust log: the Rust engine writes its acts and its hot spells there.
	// Oldest first by time: the Rust acts follow the Node lines in the list, and "the last end of a program" is the last in time, not in the list.
	const log = [...jsonlLog(join(dir, "engine.log")).read(), ...jsonlLog(join(dir, "rust.log")).read().filter((l) => l.act || l.memorySpell || l.cpuSpell || l.self)].map((l, i) => [l, i]).sort((a, b) => (Date.parse(a[0].at) || 0) - (Date.parse(b[0].at) || 0) || a[1] - b[1]).map(([l]) => l);
	const status = readJson(join(dir, "status.json"));
	const script = numbersFromLog(log, status, to - hours * HOUR, to);
	const lines = CASES.map((c) => {
		const a = app[FIELD[c]];
		const s = script[c];
		const ok = a !== null && a !== undefined && s !== null && Math.abs(a - s) < 1e-6 * Math.max(1, Math.abs(s));
		return { check: "score", case: c, ok, reason: reasonOf(a, s, ok) };
	});
	for (const line of lines) appendResult(dir, line, { now: () => now });
	return { lines, app, script };
}

/**
 * The hourly run: writes one fresh set of the 11 `score` lines for the last 24 hours, unless the last set is under an hour
 * old. The check reads the log once and keeps nothing; a throw is the caller's to log. Gives the lines, or null when skipped.
 */
export function scoreHour({ dir, now = Date.now(), state } = {}) {
	const last = readResults(dir).filter((r) => r.check === "score").map((r) => Date.parse(r.at)).filter(Number.isFinite);
	if (last.length && now - last.reduce((m, t) => Math.max(m, t), -Infinity) < HOUR) return null;
	try {
		return scoreCheck({ dir, hours: 24, now, state }).lines;
	} catch (e) {
		// A stop is written as one line, so a silent stop is seen; the caller still logs the throw.
		appendResult(dir, { check: "score", case: "error", ok: false, reason: `stopped: ${String(e?.message ?? e).slice(0, 200)}` }, { now: () => (Number.isFinite(now) ? now : Date.now()) });
		throw e;
	}
}
