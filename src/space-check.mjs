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
 * A row whose lists are capped (`bytesOf: "listed"`, written by the light version) counts when every listed folder is
 * sized, and its bytes are those folders' bytes; any other row counts only when its list holds all its folders.
 *
 * `ok` is true when the view's total and the separate measure agree within 5 percent and at most 10 percent of the
 * view's bytes have an unknown key. Counts, percentages and case names only: no path, agent or session is written.
 */

import { execFileSync } from "node:child_process";
import { appendFileSync, lstatSync } from "node:fs";
import { join } from "node:path";
import { appendResults, readResults } from "./results.mjs";
import { readJson } from "./state-file.mjs";
import { STATES, statusFile } from "./status.mjs";

const SPACE_CASES = ["agent", "session", "kind"];
const AGREE_PCT = 5;
const UNKNOWN_MAX_PCT = 10;

/** The bytes under `path` as `du` reports them (allocated blocks); 0 for a path that is gone; null when it cannot be read. */
function duBytes(path) {
	try {
		lstatSync(path);
	} catch (e) {
		if (e?.code === "ENOENT" || e?.code === "ENOTDIR") return 0;
		return null;
	}
	try {
		const kb = Number.parseInt(execFileSync("/usr/bin/du", ["-sk", path], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }), 10);
		return Number.isFinite(kb) ? kb * 1024 : null;
	} catch {
		return null;
	}
}

/** True when `path` was touched after `atMs` (its folder time moved since the walk read it); false when it cannot be told. */
function touchedAfter(path, atMs) {
	try {
		const st = lstatSync(path);
		return Math.max(st.mtimeMs, st.ctimeMs) > atMs;
	} catch {
		return false;
	}
}

const sumBytes = (row) => STATES.reduce((n, st) => n + (Number.isFinite(row.bytes?.[st]) ? row.bytes[st] : 0), 0);
// A row is compared whole when every folder it counts is listed and sized. A row that says `bytesOf: "listed"` (the light
// version, whose lists are capped and whose `bytes` sum only the listed folders) is compared by its listed folders: each
// listed folder is sized, and the row's bytes are the measure of those folders alone. Both rules add no other key.
const complete = (row) =>
	row.bytesOf === "listed"
		? STATES.every((st) => (row.sized?.[st] ?? 0) >= (row[st]?.length ?? 0) && (row.sized?.[st] ?? 0) <= (row.counts?.[st] ?? 0))
		: STATES.every((st) => (row.counts?.[st] ?? 0) === (row[st]?.length ?? 0) && (row.sized?.[st] ?? 0) === (row.counts?.[st] ?? 0));
const unknownKey = (v) => v === null || v === undefined || v === "" || v === "unknown";

/** The three readings `{ case, ok, unknownPct, viewBytes, measuredBytes }` for a status object. Pure but for `measure`. */
export function spaceReadings(status, { measure = duBytes, touched = touchedAfter, now = Date.now } = {}) {
	// The view is the walk's reading (status.at); the separate measure is read now. A row with a folder that changed in
	// between is not comparable (the disk moved by gigabytes within minutes), so it leaves both sums, as a gone one does.
	const viewAt = Date.parse(status?.at);
	const measuredAt = now();
	const rows = Array.isArray(status?.rows) ? status.rows : [];
	const whole = rows.filter(complete);
	// A folder inside any listed folder, of a whole row or not, is counted in the outer one (the engine sizes it 0).
	const paths = new Set(rows.flatMap((row) => STATES.flatMap((st) => row[st] ?? [])));
	const isOuter = (p) => {
		for (let i = p.lastIndexOf("/"); i > 0; i = p.lastIndexOf("/", i - 1)) if (paths.has(p.slice(0, i))) return false;
		return true;
	};
	// Each outer folder is measured once. A folder that is gone at measure time reads 0: the row that listed it cannot be
	// split into its folders, so it leaves both sums (the view and the separate measure cover the same rows).
	const measured = new Map();
	let unreadable = 0;
	let viewBytes = 0;
	let measuredBytes = 0;
	for (const row of whole) {
		let sum = 0;
		let gone = false;
		for (const p of STATES.flatMap((st) => row[st] ?? [])) {
			if (!isOuter(p)) continue;
			if (Number.isFinite(viewAt) && touched(p, viewAt)) gone = true;
			if (!measured.has(p)) measured.set(p, measure(p));
			const b = measured.get(p);
			if (!Number.isFinite(b)) unreadable++;
			else if (b === 0 && sumBytes(row) > 0) gone = true;
			else sum += b;
		}
		if (gone) continue;
		viewBytes += sumBytes(row);
		measuredBytes += sum;
	}
	const top = Math.max(viewBytes, measuredBytes);
	const agree = top > 0 && unreadable === 0 && Math.abs(viewBytes - measuredBytes) <= (top * AGREE_PCT) / 100;
	return SPACE_CASES.map((name) => {
		let all = 0;
		let unknown = 0;
		for (const row of rows) {
			const b = sumBytes(row);
			all += b;
			if (unknownKey(row[name])) unknown += b;
		}
		const unknownPct = all > 0 ? Math.round((unknown / all) * 1000) / 10 : 0;
		return { case: name, ok: agree && all > 0 && unknownPct <= UNKNOWN_MAX_PCT, unknownPct, viewBytes, measuredBytes, viewAt: Number.isFinite(viewAt) ? new Date(viewAt).toISOString() : null, measuredAt: new Date(measuredAt).toISOString() };
	});
}

/** Reads the status in `dir`, adds one `space-view` line for each view to `results.jsonl` and returns the readings. */
export function spaceCheck({ dir, measure = duBytes, now = Date.now, touched } = {}) {
	const status = readJson(statusFile(dir));
	const readings = spaceReadings(status, { measure, now, ...(touched ? { touched } : {}) });
	// A view that is not ok leaves one line: the view, both sizes and both times (no path), to find why it failed.
	const bad = readings.filter((r) => !r.ok);
	if (bad.length) {
		try {
			appendFileSync(join(dir, "space-check.log"), bad.map((r) => `${JSON.stringify({ view: r.case, viewBytes: r.viewBytes, measuredBytes: r.measuredBytes, viewAt: r.viewAt, measuredAt: r.measuredAt, unknownPct: r.unknownPct })}\n`).join(""));
		} catch {}
	}
	appendResults(dir, readings.map(({ case: c, ok, unknownPct }) => ({ check: "space-view", case: c, ok, unknownPct })), now());
	return readings;
}

const HOUR = 3_600_000;

/**
 * The hourly run (src/daemon.mjs): writes one fresh set of the 3 `space-view` lines, unless the last set is under an hour
 * old. It reads the walk's status.json, so no second walk; a throw is the caller's to log. Gives the readings, or null when skipped.
 */
export function spaceHour({ dir, now = Date.now(), measure, touched } = {}) {
	const last = readResults(dir).filter((r) => r.check === "space-view").map((r) => Date.parse(r.at)).filter(Number.isFinite);
	if (last.length && now - Math.max(...last) < HOUR) return null;
	return spaceCheck({ dir, measure, touched, now: () => now });
}
