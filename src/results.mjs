/**
 * src/results.mjs — `results.jsonl` in the settings folder: the one writer of the engine's own checks, one JSON line
 * for each reading, append only, kept 60 days. It holds counts and rule names only, never a path.
 *
 * The check "removals" (nothing in use): ten minutes after each removal or stop, was the thing used again? Each hour
 * adds `{ at, check: "removals", engine: "node", n, stops }`: `n` the removals and stops checked in the hour, `stops`
 * how many of them were programs. Each item that came back, and each lost planted item, adds
 * `{ at, check: "removals", engine: "node", fault: true, rule, item }` with `item` folder, program or planted.
 *
 * The check "update": after each update of the Rust engine, `{ at, check: "update", engine: "rust", commit, asked: false }`.
 * When the new binary could not read a folder it read before, or a permission question appeared, the line has
 * `asked: true, fault: true` (updateCheck below).
 *
 * How a scheduled start differs from a use: a program that runs again with launchd (process 1) as its parent started
 * by its own schedule, and is no fault. One whose parent is a live process that is not launchd was started again by
 * its owner. A folder that is there again and newer than its removal is always a fault (relief.mjs, startedByOwner).
 */

import { appendFileSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export const resultsFile = (dir) => join(dir, "results.jsonl");
const KEEP_MS = 60 * 24 * 60 * 60_000;

/** Appends one line (`at` added). A line that cannot be written is lost, never an error. */
export function appendResult(dir, line, { now = Date.now } = {}) {
	try {
		mkdirSync(dir, { recursive: true });
		appendFileSync(resultsFile(dir), `${JSON.stringify({ at: new Date(now()).toISOString(), ...line })}\n`);
	} catch {}
}

export const RESULTS = "results.jsonl";
export const KEEP_DAYS = 60;

/** Appends readings `{ check, ...fields }` (`at`: ms or text, else now); a reading with no `check` is refused. Returns how many were written. */
export function appendResults(dir, readings, now = Date.now()) {
	const lines = readings.filter((r) => r && typeof r.check === "string").map(({ at, ...rest }) => `${JSON.stringify({ at: new Date(at ?? now).toISOString(), ...rest })}\n`);
	if (lines.length) appendFileSync(resultsFile(dir), lines.join(""));
	return lines.length;
}

/** The readings of the file, oldest first, from `sinceMs` on; a line that is not JSON is left out. */
export function readResults(dir, sinceMs = 0) {
	let text;
	try {
		text = readFileSync(resultsFile(dir), "utf8");
	} catch {
		return [];
	}
	const out = [];
	for (const line of text.split("\n")) {
		try {
			const r = JSON.parse(line);
			if (Date.parse(r.at) >= sinceMs) out.push(r);
		} catch {}
	}
	return out;
}

/** Drops the lines older than 60 days (`arg`: a time in ms, or `{ now }` giving a clock). Returns the lines kept; nothing is rewritten when none is that old. */
export function pruneResults(dir, arg = Date.now()) {
	const at = typeof arg === "number" ? arg : (arg?.now ?? Date.now)();
	const file = resultsFile(dir);
	try {
		const lines = readFileSync(file, "utf8").split("\n").filter(Boolean);
		const keep = lines.filter((l) => {
			try {
				return Date.parse(JSON.parse(l).at) >= at - KEEP_MS;
			} catch {
				return false;
			}
		});
		if (keep.length === lines.length) return keep.length;
		const tmp = `${file}.${process.pid}.tmp`;
		writeFileSync(tmp, keep.length ? `${keep.join("\n")}\n` : "");
		renameSync(tmp, file);
		return keep.length;
	} catch {
		return 0;
	}
}

/** The "removals" check: `checked(r)` for each result of relief's `onChecked`, `lost(names)` for the canary, `hour()` once an hour. */
export function createRemovalsCheck({ dir, now = Date.now }) {
	// The hour's counts are kept in the settings folder, so a restart does not drop them.
	const file = join(dir, "removals-hour.json");
	let n = 0;
	let stops = 0;
	try {
		const kept = JSON.parse(readFileSync(file, "utf8"));
		if (Number.isFinite(kept.n) && Number.isFinite(kept.stops)) ({ n, stops } = kept);
	} catch {}
	const keep = () => {
		try {
			mkdirSync(dir, { recursive: true });
			writeFileSync(file, JSON.stringify({ n, stops }));
		} catch {}
	};
	const base = { check: "removals", engine: "node" };
	return {
		checked({ rule = null, stop = false, fault = false } = {}) {
			n += 1;
			if (stop) stops += 1;
			keep();
			if (fault) appendResult(dir, { ...base, fault: true, rule, item: stop ? "program" : "folder" }, { now });
		},
		lost(names = []) {
			for (const rule of names) appendResult(dir, { ...base, fault: true, rule, item: "planted" }, { now });
		},
		hour() {
			pruneResults(dir, { now });
			appendResult(dir, { ...base, n, stops }, { now });
			n = 0;
			stops = 0;
			keep();
		},
	};
}

/**
 * The "update" check: after the Rust engine was built and restarted, `readFolders()` gives the folders the new binary
 * could not read (a permission question on a new ad-hoc signed binary shows as a refused read). Adds one line with the
 * commit and `asked`; a refused folder makes it `asked: true, fault: true`. Counts only, never a path. A reader that
 * throws counts as a refusal.
 */
export function updateCheck({ dir, commit, readFolders, now = Date.now }) {
	let refused = 0;
	try {
		refused = readFolders().length;
	} catch {
		refused = 1;
	}
	const asked = refused > 0;
	appendResult(dir, { check: "update", engine: "rust", commit, asked, ...(asked ? { fault: true } : {}) }, { now });
	return { asked };
}
