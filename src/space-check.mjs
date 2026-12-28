/**
 * src/space-check.mjs — the "space-view" check: does each space view (by agent, by session, by kind) add up to the
 * same space as a separate measure of the same folders, and how much of it is unknown?
 *
 * It reads `status.json` (the walk the views already come from, so no second walk of the disk) and, for the rows whose
 * folders are all listed and all sized, sizes each listed folder again with `measure` (`du` by default). A folder inside
 * another listed folder is left out, as the engine counts it once, in the outer one. One line for each view goes to
 * `results.jsonl` through its one writer (src/results.mjs):
 *
 *   { at, check: "space-view", case: "agent"|"session"|"kind", ok, unknownPct }
 *
 * `ok` is true when the view's total and the separate measure agree within 5 percent and at most 10 percent of the
 * view's bytes have an unknown key. Counts, percentages and case names only: no path, agent or session is written.
 */

import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { appendResults } from "./results.mjs";
import { STATES, statusFile } from "./status.mjs";

export const SPACE_CASES = ["agent", "session", "kind"];
export const AGREE_PCT = 5;
export const UNKNOWN_MAX_PCT = 10;

/** The bytes under `path` as `du` reports them (allocated blocks); null when it cannot be read. */
export function duBytes(path) {
	try {
		const kb = Number.parseInt(execFileSync("/usr/bin/du", ["-sk", path], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }), 10);
		return Number.isFinite(kb) ? kb * 1024 : null;
	} catch {
		return null;
	}
}

const sumBytes = (row) => STATES.reduce((n, st) => n + (Number.isFinite(row.bytes?.[st]) ? row.bytes[st] : 0), 0);
const complete = (row) => STATES.every((st) => (row.counts?.[st] ?? 0) === (row[st]?.length ?? 0) && (row.sized?.[st] ?? 0) === (row.counts?.[st] ?? 0));

/** The three readings `{ case, ok, unknownPct, viewBytes, measuredBytes }` for a status object. Pure but for `measure`. */
export function spaceReadings(status, { measure = duBytes } = {}) {
	const rows = Array.isArray(status?.rows) ? status.rows : [];
	const whole = rows.filter(complete);
	const paths = new Set(whole.flatMap((row) => STATES.flatMap((st) => row[st] ?? [])));
	const outer = [...paths].filter((p) => {
		for (let i = p.lastIndexOf("/"); i > 0; i = p.lastIndexOf("/", i - 1)) if (paths.has(p.slice(0, i))) return false;
		return true;
	});
	let measuredBytes = 0;
	let unreadable = 0;
	for (const p of outer) {
		const b = measure(p);
		if (Number.isFinite(b)) measuredBytes += b;
		else unreadable++;
	}
	const viewBytes = whole.reduce((n, row) => n + sumBytes(row), 0);
	const top = Math.max(viewBytes, measuredBytes);
	const agree = top > 0 && unreadable === 0 && Math.abs(viewBytes - measuredBytes) <= (top * AGREE_PCT) / 100;
	return SPACE_CASES.map((name) => {
		let all = 0;
		let unknown = 0;
		for (const row of rows) {
			const b = sumBytes(row);
			all += b;
			if (row[name] === null || row[name] === undefined || row[name] === "unknown") unknown += b;
		}
		const unknownPct = all > 0 ? Math.round((unknown / all) * 1000) / 10 : 0;
		return { case: name, ok: agree && all > 0 && unknownPct <= UNKNOWN_MAX_PCT, unknownPct, viewBytes, measuredBytes };
	});
}

/** Reads the status in `dir`, adds one `space-view` line for each view to `results.jsonl` and returns the readings. */
export function spaceCheck({ dir, measure = duBytes, now = Date.now } = {}) {
	let status = null;
	try {
		status = JSON.parse(readFileSync(statusFile(dir), "utf8"));
	} catch {}
	const readings = spaceReadings(status, { measure });
	appendResults(dir, readings.map(({ case: c, ok, unknownPct }) => ({ check: "space-view", case: c, ok, unknownPct })), now());
	return readings;
}
