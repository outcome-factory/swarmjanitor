/**
 * src/help.mjs — "how much Swarm Janitor helped": the numbers an owner can repeat to others, each with how it is worked
 * out. They come from the engine log only (the same lines `report --since` reads), over a window [from, to):
 *
 *   space       space won (bytes) and per day (bytes over the days the log covers).
 *   diskFull    when the disk would have been full without it: each disk line gives the free space at that time; less
 *               all that was cleared since the window's start. The first time that reaches 0 is the date ("reached");
 *               when it never does, the line through the first and last points is followed to 0 ("projected"); a
 *               line that does not fall gives null. It assumes the leftovers would have stayed.
 *   memory      memory won (MB) by ended processes.
 *   hot         how long the Mac was hot: memory and CPU spells joined, overlap counted once, in seconds.
 *   makers      the share of the space won that each company and each source made, largest first.
 *
 * A number the log does not hold is null, never 0. Nothing here counts agents or tokens: the logs cannot show them,
 * because the number of agents changes for many other reasons; that needs a trial with Swarm Janitor on and off.
 * The separate check, scripts/help-check.mjs, works the same numbers out again from the raw log lines.
 */

import { afterNumbers, spellPoints, wonLines } from "./after.mjs";
import { UNKNOWN } from "./makers.mjs";

/** How each number is worked out, in words the panel shows when the number is opened. */
export const EXPLAIN = Object.freeze({
	space: "Space won is the size of the folders Swarm Janitor removed in this period, each counted when it went. A folder that came back within a day is not counted. Per day is that total over the days the engine log covers.",
	diskFull: "Each minute the engine logs the lowest free disk. From each reading we take away all the space cleared since the start of the period. The first time that reaches zero is the date. When it never does, the line through the first and last readings is followed to zero. This assumes the leftovers would have stayed on the disk.",
	memory: "Memory won is the memory the processes that Swarm Janitor ended were holding when they ended. A process that started again within ten minutes is not counted.",
	hotTime: "Hot time is how long memory or CPU pressure stayed high, from the engine's own spell lines. Memory and CPU spells that overlap are counted once.",
	makerShare: "Each removal is logged with the company and the source that made it. The share is that maker's part of the space won; a maker nothing shows is listed as unknown.",
});

const timeOf = (l) => Date.parse(l.at);
const round1 = (v) => Math.round(v * 10) / 10;

/** The joined length in seconds of the spells (memory and CPU) that touch the window, cut to it. */
function hotSeconds(lines, win) {
	const spans = ["memory", "cpu"]
		.flatMap((k) => spellPoints(lines, k, win))
		.map((p) => [Math.max(Date.parse(p.start), win.from), Math.min(Date.parse(p.end), win.to)])
		.filter(([s, e]) => e > s)
		.sort((a, b) => a[0] - b[0]);
	let total = 0;
	let cur = null;
	for (const [s, e] of spans) {
		if (cur && s <= cur[1]) cur[1] = Math.max(cur[1], e);
		else {
			if (cur) total += cur[1] - cur[0];
			cur = [s, e];
		}
	}
	if (cur) total += cur[1] - cur[0];
	return Math.round(total / 1000);
}

/** When the disk would have been full: `{ at, kind }` (kind "reached", "projected" or null with at null). */
export function diskFullAt(points) {
	// points: [{ t, free, cleared }] oldest first; the free space less all cleared since the start.
	const left = points.map((p) => ({ t: p.t, v: p.free - p.cleared }));
	const hit = left.find((p) => p.v <= 0);
	if (hit) return { at: new Date(hit.t).toISOString(), kind: "reached" };
	if (left.length < 2) return { at: null, kind: null };
	const first = left[0];
	const last = left[left.length - 1];
	const slope = (last.v - first.v) / (last.t - first.t);
	if (!(slope < 0)) return { at: null, kind: null };
	return { at: new Date(last.t + last.v / -slope).toISOString(), kind: "projected" };
}

/** The share each value of `field` (company or source) made of the bytes won, largest first; null when no space was won. */
function shares(won, field) {
	const by = new Map();
	let total = 0;
	for (const a of won) {
		if (!(a.act.act === "remove" && Number.isFinite(a.act.freedBytes) && a.act.freedBytes > 0)) continue;
		const m = a.act.maker?.[field];
		const name = typeof m === "string" && m ? m : UNKNOWN;
		by.set(name, (by.get(name) ?? 0) + a.act.freedBytes);
		total += a.act.freedBytes;
	}
	if (!total) return null;
	return [...by].sort((x, y) => y[1] - x[1] || (x[0] < y[0] ? -1 : 1)).map(([name, bytes]) => ({ name, bytes, share: Math.round((bytes / total) * 1000) / 10 }));
}

/**
 * The help numbers of the window [from, to) in ms from the engine log lines. Every number is null when the log does
 * not reach into the window.
 */
export function helpNumbers(lines, { from, to }) {
	const after = afterNumbers(lines, { from, to });
	const none = { covered: false, space: null, diskFull: null, memory: null, hot: null, makers: null };
	if (!after.covered) return none;
	const inside = lines.filter((l) => {
		const t = timeOf(l);
		return t >= from && t < to;
	});
	const won = wonLines(lines, inside);
	const wonSet = new Set(won);
	const hot = hotSeconds(lines, { from, to });
	const days = after.coveredHours / 24;
	const space = { bytes: after.freedBytes, perDayBytes: days > 0 ? Math.round(after.freedBytes / days) : null };

	let cleared = 0;
	const events = inside
		.map((l) => ({ t: timeOf(l), free: l.disk?.lowestBytes, won: wonSet.has(l) && l.act.act === "remove" && Number.isFinite(l.act.freedBytes) ? l.act.freedBytes : 0 }))
		.filter((e) => Number.isFinite(e.t) && (Number.isFinite(e.free) || e.won))
		.sort((a, b) => a.t - b.t);
	const points = [];
	for (const e of events) {
		cleared += e.won;
		if (Number.isFinite(e.free)) points.push({ t: e.t, free: e.free, cleared });
	}
	const diskFull = diskFullAt(points);

	return {
		covered: true,
		space,
		diskFull: points.length ? diskFull : null,
		memory: { mb: after.freedMb },
		hot: { seconds: hot, hours: round1(hot / 3600) },
		makers: { companies: shares(won, "company"), sources: shares(won, "source") },
	};
}

/** The five cases written to results.jsonl, each from the number it names: `[case, value]`; a null or empty value is false. */
export const HELP_CASES = ["space", "disk-full-date", "memory", "hot-time", "maker-share"];

/** The value of each case in the panel's answer for one window (null when empty). */
export function caseValues(h) {
	const list = (l) => (Array.isArray(l) && l.length ? l : null);
	return {
		space: h?.space?.bytes > 0 ? h.space.bytes : null,
		"disk-full-date": h?.diskFull?.at ?? null,
		memory: h?.memory?.mb > 0 ? h.memory.mb : null,
		"hot-time": h?.hot?.seconds > 0 ? h.hot.seconds : null,
		"maker-share": list(h?.makers?.companies) && list(h?.makers?.sources) ? JSON.stringify([h.makers.companies, h.makers.sources]) : null,
	};
}
