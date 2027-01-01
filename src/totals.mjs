/**
 * src/totals.mjs — the small history the dashboard reads for months. The engine log is cut at 5 MB and holds about
 * seven hours of act lines, so a window cannot read it each time. This keeps, for each UTC hour and each combination of
 * app, company, type, source, agent, session and rule, what the acts did: `count` (acts that took), `bytes` (space
 * won), `mb` (memory won) and `kept` (acts that did not take: the item was kept). It keeps the largest single items of
 * each hour too (`BIG` by space and `BIG` by memory).
 *
 * One file for each UTC day, `totals/<day>.json.gz` in the settings folder: `{ v, d, h, b }` with `d` the strings used
 * that day (each kept once), `h` the rows of each hour (`[app, company, type, source, agent, session, rule]` as numbers
 * into `d`, then count, bytes, mb, kept) and `b` the largest items of each hour. One day is one small file, so a read of 30
 * days opens 30 files, and a year stays a few MB. Files older than `KEEP_DAYS` days are removed.
 *
 * The rows are added as acts happen (`createTotals().add`), saved once a minute at most and at the end of each hour.
 * Each act is also appended, without its target or reason, to `acts.jsonl` (kept 60 days, never rotated with the engine
 * log). At the end of each hour `checkHours` adds that file up again, compares each full hour with what was kept, and
 * writes one `history-hour` line for it to results.jsonl (src/results.mjs). The first run seeds the file from the
 * engine log. The folder holds paths and session names of this Mac only.
 */

import { mkdirSync, readFileSync, statSync, unlinkSync, writeFileSync } from "node:fs";
import { listDir } from "./walk.mjs";
import { join } from "node:path";
import { gunzipSync, gzipSync } from "node:zlib";
import { UNKNOWN } from "./makers.mjs";
import { readJson, writeAtomic, writeJson } from "./state-file.mjs";
import { jsonlLog } from "./jsonl-log.mjs";
import { appendResult, readResults } from "./results.mjs";

const TOTALS_DIR = "totals";
const KEEP_DAYS = 400;
const BIG = 5;
const DIMS = ["app", "company", "type", "source", "agent", "session"];
const HOUR_MS = 3_600_000;
const SAVE_EVERY_MS = 60_000;
const ACTS_KEEP_MS = 60 * 24 * HOUR_MS;
const CHECK_HOURS = 48;

export const totalsDir = (dir) => join(dir, TOTALS_DIR);
const actsLog = (dir) => jsonlLog(join(dir, "acts.jsonl"), { keepMs: ACTS_KEEP_MS });
const startFile = (dir) => join(dir, "acts-start.json");

/** The act as the kept act file holds it: the numbers and the makers, never the target, the reason or a path. */
function slimAct(a) {
	const m = a.maker ?? {};
	return { act: a.act, rule: a.rule, maker: Object.fromEntries(DIMS.filter((k) => typeof m[k] === "string" && m[k]).map((k) => [k, m[k]])), done: !!a.done, freedBytes: a.freedBytes, freedMb: a.freedMb };
}
/** The UTC hour of a time in ms, as `2026-12-27T14`. */
export const hourOf = (ms) => new Date(ms).toISOString().slice(0, 13);
const hourStart = (hour) => Date.parse(`${hour}:00:00Z`);
const dayOf = (hour) => hour.slice(0, 10);
const num = (v) => (Number.isFinite(v) && v > 0 ? v : 0);

const newHour = () => ({ rows: new Map(), big: [], free: null });

/** Adds one act record (`{ act, rule, maker, done, freedBytes, freedMb, target }`) to the hour `h` of `hours` (a Map). */
export function addAct(hours, at, record) {
	const hour = hourOf(at);
	const h = hours.get(hour) ?? hours.set(hour, newHour()).get(hour);
	const m = record.maker ?? {};
	const dims = [...DIMS.map((k) => (typeof m[k] === "string" && m[k] ? m[k] : UNKNOWN)), record.rule ?? UNKNOWN];
	const key = dims.join("\u0000");
	const row = h.rows.get(key) ?? h.rows.set(key, { dims, n: [0, 0, 0, 0] }).get(key);
	if (!record.done) {
		row.n[3] += 1;
		return;
	}
	const bytes = num(record.freedBytes);
	const mb = num(record.freedMb);
	row.n[0] += 1;
	row.n[1] += bytes;
	row.n[2] += mb;
	if (bytes || mb) {
		h.big.push({ at: new Date(at).toISOString(), act: record.act, target: String(record.target ?? ""), rule: dims[6], app: dims[0], bytes, mb });
		if (h.big.length > BIG * 4) trimBig(h);
	}
}

/** Keeps the `BIG` largest by space and the `BIG` largest by memory. */
function trimBig(h) {
	const byBytes = [...h.big].sort((a, b) => b.bytes - a.bytes).slice(0, BIG);
	const byMb = [...h.big].sort((a, b) => b.mb - a.mb).slice(0, BIG);
	h.big = [...new Set([...byBytes, ...byMb])].filter((x) => x.bytes || x.mb);
}

/** The hours of act lines (`{ at, act }` objects, in any order) as a Map from hour to `{ rows, big }`. */
function foldActs(lines) {
	const hours = new Map();
	for (const line of lines) {
		const at = Date.parse(line?.at);
		if (Number.isFinite(at) && line.act && typeof line.act === "object") addAct(hours, at, line.act);
	}
	for (const h of hours.values()) trimBig(h);
	return hours;
}

/** The rows of one hour as `{ key: "n,n,n,n" }` text, so two hours compare as plain data. */
const signature = (h) => {
	const out = {};
	for (const [key, r] of h?.rows ?? []) if (r.n.some(Boolean)) out[key] = r.n.join(",");
	return JSON.stringify(Object.entries(out).sort(([a], [b]) => (a < b ? -1 : 1)));
};

// --- the day files ---------------------------------------------------------------------------------------------

const dayFile = (dir, day) => join(totalsDir(dir), `${day}.json.gz`);

/** One day file as `{ hours: Map }`, or null when there is none or it cannot be read. */
const dayCache = new Map();
const DAY_CACHE_MAX = 40;

/** The only reader of the gzipped day file. A read caches the parsed file by its size, change time and inode: a rewrite (a new file renamed in) misses. */
function readDayFile(dir, day) {
	const path = dayFile(dir, day);
	try {
		const st = statSync(path);
		const key = `${st.size}:${st.mtimeMs}:${st.ino}`;
		const hit = dayCache.get(path);
		if (hit?.key === key) return hit.f;
		const f = JSON.parse(gunzipSync(readFileSync(path)).toString("utf8"));
		if (f?.v !== 1 || !Array.isArray(f.d) || !f.h) return null;
		dayCache.delete(path);
		dayCache.set(path, { key, f });
		if (dayCache.size > DAY_CACHE_MAX) dayCache.delete(dayCache.keys().next().value);
		return f;
	} catch {
		dayCache.delete(path);
		return null;
	}
}

const decodeRows = (f, hour) =>
	(f.h[hour] ?? []).map((r) => ({ dims: r.slice(0, 7).map((i) => f.d[i]), n: r.slice(7) }));

/** The hours of one day file as a Map from hour to `{ rows, big }`. */
function loadHours(dir, day) {
	const hours = new Map();
	const f = readDayFile(dir, day);
	if (!f) return hours;
	for (const hh of new Set([...Object.keys(f.h), ...Object.keys(f.f ?? {})])) {
		const h = newHour();
		for (const r of decodeRows(f, hh)) h.rows.set(r.dims.join("\u0000"), r);
		h.big = f.b?.[hh] ?? [];
		h.free = num(f.f?.[hh]) || null;
		hours.set(`${day}T${hh}`, h);
	}
	return hours;
}

/** Writes the hours of `day` as one file (a new file, then a rename). Gives false when it could not write. */
function saveDay(dir, day, hours) {
	const d = [];
	const index = new Map();
	const id = (s) => index.get(s) ?? (d.push(s), index.set(s, d.length - 1), d.length - 1);
	const h = {};
	const b = {};
	const fr = {};
	for (const [hour, v] of [...hours].sort(([x], [y]) => (x < y ? -1 : 1))) {
		if (dayOf(hour) !== day) continue;
		const key = hour.slice(11);
		const rows = [...v.rows.values()].filter((r) => r.n.some(Boolean));
		if (v.free) fr[key] = v.free;
		if (!rows.length) continue;
		h[key] = rows.map((r) => [...r.dims.map(id), ...r.n]);
		if (v.big.length) b[key] = v.big;
	}
	try {
		mkdirSync(totalsDir(dir), { recursive: true });
		const body = gzipSync(JSON.stringify({ v: 1, d, h, b, f: fr }));
		writeAtomic(dayFile(dir, day), (fd) => writeFileSync(fd, body));
		return true;
	} catch {
		return false;
	}
}

/** Replaces the given hours of the store with `hours` (a Map, hour to `{ rows, big }`), a day file at a time. */
export function storeHours(dir, hours) {
	const days = new Set([...hours.keys()].map(dayOf));
	for (const day of days) {
		const all = loadHours(dir, day);
		for (const [hour, v] of hours) if (dayOf(hour) === day) all.set(hour, v);
		saveDay(dir, day, all);
	}
}

/** Removes the day files older than `KEEP_DAYS` days. */
function pruneTotals(dir, now = Date.now()) {
	const oldest = new Date(now - KEEP_DAYS * 24 * HOUR_MS).toISOString().slice(0, 10);
	try {
		for (const f of listDir(totalsDir(dir))) if (/^\d{4}-\d{2}-\d{2}\.json\.gz$/.test(f) && f.slice(0, 10) < oldest) unlinkSync(join(totalsDir(dir), f));
	} catch {}
}

// --- adding while the engine runs ------------------------------------------------------------------------------

/**
 * The live part: `add(record)` for each act, `flush()` to save what changed, `stop()` at the end. A restart goes on
 * from what the day file holds, so the rows of the hour it stopped in are not lost.
 */
export function createTotals({ dir, now = Date.now }) {
	const hours = new Map();
	const dirty = new Set();
	let savedAt = -Infinity;
	const flush = () => {
		if (!dirty.size) return;
		const mine = new Map([...dirty].map((hour) => [hour, hours.get(hour)]));
		storeHours(dir, mine);
		dirty.clear();
		savedAt = now();
		// Only this hour and the one before stay in memory.
		const keep = new Set([hourOf(now()), hourOf(now() - HOUR_MS)]);
		for (const hour of [...hours.keys()]) if (!keep.has(hour)) hours.delete(hour);
	};
	return {
		add(record, at = now()) {
			try {
				const hour = hourOf(at);
				actsLog(dir).append({ at: new Date(at).toISOString(), act: slimAct(record) });
				if (!hours.has(hour)) for (const [k, v] of loadHours(dir, dayOf(hour))) if (!hours.has(k)) hours.set(k, v);
				addAct(hours, at, record);
				dirty.add(hour);
				if (now() - savedAt >= SAVE_EVERY_MS) flush();
			} catch {}
		},
		flush() {
			try {
				flush();
			} catch {}
		},
		/** Saves what changed when the last save is `SAVE_EVERY_MS` old: called on the engine's tick, so acts before a quiet spell are saved too. */
		due() {
			if (dirty.size && now() - savedAt >= SAVE_EVERY_MS) this.flush();
		},
		/** Keeps the free disk space the engine read at `at` as the last reading of its hour (read from the platform each hour, no new walk). */
		free(bytes, at = now()) {
			try {
				if (!(bytes > 0)) return;
				const hour = hourOf(at);
				if (!hours.has(hour)) for (const [k, v] of loadHours(dir, dayOf(hour))) if (!hours.has(k)) hours.set(k, v);
				const h = hours.get(hour) ?? hours.set(hour, newHour()).get(hour);
				h.free = bytes;
				dirty.add(hour);
			} catch {}
		},
		stop() {
			this.flush();
		},
	};
}

// --- reading --------------------------------------------------------------------------------------------------

/**
 * The totals of the last `days` days (UTC hours from `now` back): `hours`, one `{ hour, count, bytes, mb, kept }` for each
 * hour that had anything, `rows` the combinations of each hour as arrays (`FIELDS` names the places), `total`, and `big`,
 * the largest single items. A day file that cannot be read counts as no rows.
 */
const FIELDS = ["hour", ...DIMS, "rule", "count", "bytes", "mb", "kept"];
export function readTotals(dir, { days = 30, now = Date.now() } = {}) {
	const from = hourOf(now - days * 24 * HOUR_MS);
	const to = hourOf(now);
	const out = { days, from, to, total: { count: 0, bytes: 0, mb: 0, kept: 0 }, hours: [], rows: [], big: [], disk: [] };
	for (let t = Date.parse(`${dayOf(from)}T00:00:00Z`); t <= now; t += 24 * HOUR_MS) {
		const day = new Date(t).toISOString().slice(0, 10);
		const f = readDayFile(dir, day);
		if (!f) continue;
		for (const hh of Object.keys(f.f ?? {}).sort()) {
			const hour = `${day}T${hh}`;
			if (hour >= from && hour <= to && num(f.f[hh])) out.disk.push({ at: new Date(hourStart(hour)).toISOString(), freeBytes: f.f[hh] });
		}
		for (const hh of Object.keys(f.h).sort()) {
			const hour = `${day}T${hh}`;
			if (hour < from || hour > to) continue;
			const sum = { hour, count: 0, bytes: 0, mb: 0, kept: 0 };
			const d = f.d;
			const rows = out.rows;
			for (const r of f.h[hh]) {
				rows.push([hour, d[r[0]], d[r[1]], d[r[2]], d[r[3]], d[r[4]], d[r[5]], d[r[6]], r[7], r[8], r[9], r[10]]);
				sum.count += r[7];
				sum.bytes += r[8];
				sum.mb += r[9];
				sum.kept += r[10];
			}
			out.hours.push(sum);
			for (const k of ["count", "bytes", "mb", "kept"]) out.total[k] += sum[k];
			out.big.push(...(f.b?.[hh] ?? []));
		}
	}
	out.big = [...out.big].sort((a, b) => b.bytes - a.bytes || b.mb - a.mb).slice(0, BIG * 2);
	return out;
}

/** The part a stopped program (type `process`) counts as in the source, agent and session splits when it has none. */
const PROGRAM = "program";

/** The splits of the dashboard, each a field of a cleared line. */
export const SPLITS = ["app", "type", "source", "company", "agent", "session", "rule"];

/**
 * What `GET /v1/cleared` gives for a period (`today`, `7d`, `30d`, `all`): `items`, one line for each hour and each
 * combination of the seven parts that cleared something, and one for each that left something alone (`what` and `reason`
 * are null: the totals keep groups, not items), and `disk`, the free-disk points. A part nothing knows is null.
 */
export function clearedLines(dir, { period = "7d", now = Date.now() } = {}) {
	const today = new Date(now).toISOString().slice(0, 10);
	const t = readTotals(dir, { days: period === "all" ? KEEP_DAYS : period === "30d" ? 30 : 7, now });
	const keep = (hour) => period !== "today" || hour.startsWith(today);
	const part = (v) => (typeof v === "string" && v !== UNKNOWN ? v : null);
	const items = [];
	for (const [hour, app, company, type, source, agent, session, rule, count, bytes, mb, kept] of t.rows) {
		if (!keep(hour)) continue;
		const at = new Date(hourStart(hour)).toISOString();
		// A stopped program has no source, agent or session: the splits name that part "program".
		const own = (v) => part(v) ?? (part(type) === "process" ? PROGRAM : null);
		const line = { app: part(app), type: part(type), source: own(source), company: part(company), agent: own(agent), session: own(session), rule: part(rule), what: null, reason: null };
		if (count) items.push({ at, outcome: "cleared", count, bytes, memoryMb: mb, ...line });
		if (kept) items.push({ at, outcome: "left", count: kept, bytes: 0, memoryMb: 0, ...line });
	}
	return { items, disk: t.disk.filter((p) => keep(p.at.slice(0, 13))) };
}

/**
 * The check "split": for each split, add up the parts of the cleared lines (an unknown part is a part too) over the hours
 * the engine log holds, compare the sum of each measure with the log's own total for the same hours, and write
 * `{ at, check: "split", case, ok }` to results.jsonl. A split where every part is unknown is false, as is one whose sums
 * differ. Gives the lines written; nothing is written while the log holds no full hour.
 */
export function checkSplits(dir, { now = Date.now() } = {}) {
	const { lines, firstAt, firstActs } = readLogActs(dir);
	if (firstAt === null) return [];
	const logged = foldActs(lines);
	// Every log that holds acts must cover the window: it starts at the first full hour after the latest first act of them.
	const anchor = firstActs.length ? Math.max(...firstActs) : firstAt;
	const from = hourOf(hourStart(hourOf(anchor)) + HOUR_MS);
	const to = hourOf(now - HOUR_MS);
	if (from > to) return [];
	const want = { count: 0, bytes: 0, mb: 0 };
	for (const [hour, h] of logged) {
		if (hour < from || hour > to) continue;
		for (const r of h.rows.values()) [want.count, want.bytes, want.mb] = [want.count + r.n[0], want.bytes + r.n[1], want.mb + r.n[2]];
	}
	const mine = clearedLines(dir, { period: "all", now }).items.filter((i) => i.outcome === "cleared" && i.at.slice(0, 13) >= from && i.at.slice(0, 13) <= to);
	const written = [];
	for (const split of SPLITS) {
		const parts = new Map();
		for (const i of mine) {
			const p = parts.get(i[split]) ?? { count: 0, bytes: 0, mb: 0 };
			[p.count, p.bytes, p.mb] = [p.count + i.count, p.bytes + i.bytes, p.mb + i.memoryMb];
			parts.set(i[split], p);
		}
		const sum = [...parts.values()].reduce((a, p) => ({ count: a.count + p.count, bytes: a.bytes + p.bytes, mb: a.mb + p.mb }), { count: 0, bytes: 0, mb: 0 });
		const known = [...parts.keys()].some((k) => k !== null);
		const ok = (known || mine.length === 0) && sum.count === want.count && sum.bytes === want.bytes && sum.mb === want.mb;
		const line = { check: "split", case: split, ok };
		// A line whose sums differ names both totals (count, bytes, mb), so a later failure shows its numbers.
		if (sum.count !== want.count || sum.bytes !== want.bytes || sum.mb !== want.mb) Object.assign(line, { sum: [sum.count, sum.bytes, sum.mb], log: [want.count, want.bytes, want.mb] });
		appendResult(dir, line, { now: () => now });
		written.push(line);
	}
	return written;
}

// --- the check against the log ---------------------------------------------------------------------------------

// The time counts to the second: the log stamps a line a few ms after the kept act file stamped the same act.
const slimKey = (at, act) => `${typeof at === "string" ? at.slice(0, 19) : at}|${JSON.stringify(slimAct(act))}`;

/**
 * Joins lists of `{ at, act }` lines (oldest list first) into one list, oldest line first. An act that two lists hold is
 * counted once: for each act, the most any one list holds of it. The line of the first list that holds it is kept.
 */
export function mergeActs(...lists) {
	const seen = new Map();
	for (const list of lists) {
		const mine = new Map();
		for (const l of list) {
			const key = slimKey(l.at, l.act);
			const n = (mine.get(key) ?? 0) + 1;
			mine.set(key, n);
			const e = seen.get(key);
			if (!e) seen.set(key, { line: l, n: 1 });
			else if (n > e.n) {
				e.n = n;
				e.extra = [...(e.extra ?? []), l];
			}
		}
	}
	const out = [];
	for (const e of seen.values()) {
		out.push(e.line);
		for (const x of e.extra ?? []) out.push(x);
	}
	return out.sort((a, b) => Date.parse(a.at) - Date.parse(b.at));
}

const isAct = (l) => l.act && typeof l.act === "object";

/**
 * The act lines of both logs: the engine log of the Node engine and the Rust engine's `rust.log`, each with its older copy
 * (one act in both counts once), oldest first. `firstAt` is the time of the first line of either log, or null. `light` is
 * how many acts of the Rust log each hour holds, `held` the hours that any line of either log is in.
 */
function readLogActs(dir) {
	const node = jsonlLog(join(dir, "engine.log")).read();
	const light = jsonlLog(join(dir, "rust.log")).read();
	const times = [];
	const held = new Set();
	for (const l of node) times.push(Date.parse(l.at));
	for (const l of light) times.push(Date.parse(l.at));
	let firstAt = null;
	for (const t of times) {
		if (!Number.isFinite(t)) continue;
		held.add(hourOf(t));
		if (firstAt === null || t < firstAt) firstAt = t;
	}
	const lightActs = light.filter(isAct);
	const count = new Map();
	for (const l of lightActs) {
		const t = Date.parse(l.at);
		if (Number.isFinite(t)) count.set(hourOf(t), (count.get(hourOf(t)) ?? 0) + 1);
	}
	const firstActs = [];
	for (const v of [node.filter(isAct), lightActs]) {
		let first = Infinity;
		for (const l of v) {
			const t = Date.parse(l.at);
			if (Number.isFinite(t) && t < first) first = t;
		}
		if (first !== Infinity && v.length) firstActs.push(first);
	}
	return { lines: mergeActs(node.filter(isAct), lightActs), firstAt, firstActs, light: count, held };
}

/** The act lines of the kept act file from the hour `from` on (a line is `{ at, act }`, oldest first). */
function readKeptActs(dir, from) {
	return actsLog(dir).read().filter((l) => typeof l.at === "string" && l.at.slice(0, 13) >= from);
}

/**
 * The start of the kept act file, in ms. At the first run the engine log is the truth for the hours it holds: its acts
 * replace the kept ones from its first line on, and its first hour is the one partial hour. Later runs read the file.
 */
function actsStart(dir, now) {
	const saved = readJson(startFile(dir));
	if (Number.isFinite(saved?.at)) return saved.at;
	const { lines, firstAt } = readLogActs(dir);
	const kept = actsLog(dir).read();
	const before = firstAt === null ? kept : kept.filter((l) => Date.parse(l.at) < firstAt);
	const at = firstAt ?? (kept.length ? Date.parse(kept[0].at) : now);
	if (firstAt !== null) {
		actsLog(dir).writeAll([...before, ...lines.map((l) => ({ at: l.at, act: slimAct(l.act) }))]);
	}
	writeJson(startFile(dir), { at });
	return at;
}

/**
 * At the end of each hour: for each full hour of the last 48 that the kept act file (acts.jsonl, which the engine log's
 * cut never touches) holds, fill the hours nothing kept, add the acts up again, compare them with what was kept and write
 * `{ at, check: "history-hour", case: "<hour>", ok }` to results.jsonl. The hour in which the file starts is partial and
 * is filled but not checked. Gives the lines written. `totals` is the live part, saved first.
 */
export function checkHours(dir, { now = Date.now(), totals = null } = {}) {
	totals?.flush();
	const firstAt = actsStart(dir, now);
	const current = hourOf(now);
	const first = hourOf(firstAt);
	const windowStart = hourOf(Math.max(firstAt, now - CHECK_HOURS * HOUR_MS));
	// The acts of both logs join the kept act file (one act in both counts once), so a roll of a log loses none.
	const logs = readLogActs(dir);
	const keptAll = actsLog(dir).read();
	const slimLogs = logs.lines.map((l) => ({ at: l.at, act: slimAct(l.act) }));
	const all = mergeActs(keptAll, slimLogs);
	if (all.length > keptAll.length) actsLog(dir).writeAll(all);
	const windowActs = all.filter((l) => typeof l.at === "string" && l.at.slice(0, 13) >= windowStart);
	const logged = foldActs(windowActs);
	for (const l of windowActs) logs.held.add(l.at.slice(0, 13));
	const lines = new Map();
	for (const r of readResults(dir)) if (r.check === "history-hour" && typeof r.case === "string") lines.set(r.case, r);
	// Fill: each hour of the log that the store holds nothing for (the current hour too, so the live part goes on from it).
	const fill = new Map();
	const days = new Map();
	const storedDay = (day) => days.get(day) ?? days.set(day, loadHours(dir, day)).get(day);
	for (const [hour, h] of logged) {
		if (!storedDay(dayOf(hour)).has(hour)) fill.set(hour, h);
	}
	if (fill.size) {
		storeHours(dir, fill);
		days.clear();
	}
	const done = readResults(dir)
		.filter((r) => r.check === "history-hour" && typeof r.case === "string")
		.map((r) => r.case)
		.sort()
		.at(-1);
	const written = [];
	const write = (hour, ok) => {
		// An hour that no log holds is missing, never 0: its line says so and has no `light`.
		const line = logs.held.has(hour) ? { check: "history-hour", case: hour, ok, light: logs.light.get(hour) ?? 0 } : { check: "history-hour", case: hour, ok, missing: true };
		appendResult(dir, line, { now: () => now });
		written.push(line);
	};
	const repair = new Map();
	for (let t = Math.max(hourStart(first) + HOUR_MS, hourStart(windowStart)); hourOf(t) < current; t += HOUR_MS) {
		const hour = hourOf(t);
		const seen = done !== undefined && hour <= done;
		const same = signature(storedDay(dayOf(hour)).get(hour)) === signature(logged.get(hour));
		const have = lines.get(hour);
		// A line written before `light` existed is written again once, with it.
		if (same && seen && (Number.isInteger(have?.light) || have?.missing === true || !have)) continue;
		if (same) write(hour, true);
		else {
			// The log still holds this whole hour (it starts after the first, partial one): it is the truth. A wrong hour is
			// written down once as false, rewritten from the log, and then a new line says ok: the newest line of an hour counts.
			if (!seen) write(hour, false);
			repair.set(hour, logged.get(hour) ?? newHour());
			write(hour, true);
		}
	}
	if (repair.size) storeHours(dir, repair);
	pruneTotals(dir, now);
	actsLog(dir).prune(now);
	return written;
}
