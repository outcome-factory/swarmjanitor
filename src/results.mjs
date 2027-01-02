/**
 * src/results.mjs — `results.jsonl` in the settings folder: the one writer of the engine's own checks, one JSON line
 * for each reading, append only, kept 60 days. It holds counts and rule names only, never a path.
 *
 * The check "removals" (nothing in use): ten minutes after each removal or stop, was the thing used again? Each hour
 * adds `{ at, check: "removals", engine: "node", n, stops }`: `n` the removals and stops checked in the hour, `stops`
 * how many of them were programs. Each item that came back, and each lost planted item, adds
 * `{ at, check: "removals", engine: "node", fault: true, rule, item }` with `item` folder, program or planted.
 *
 * The check "update": 10 minutes after each update of the Rust engine, `{ at, check: "update", engine: "rust", commit, asked: false, boxes }`.
 * `boxes` is the number of permission boxes macOS showed in those 10 minutes, and is left out when the window list could not be read.
 * When the new binary could not read a folder it read before, the line has `asked: true, fault: true` (updateCheck below).
 *
 * How a scheduled start differs from a use: a program that runs again with launchd (process 1) as its parent started
 * by its own schedule, and is no fault. One whose parent is a live process that is not launchd was started again by
 * its owner. A folder that is there again and newer than its removal is always a fault (relief.mjs, startedByOwner).
 */

import { rmSync } from "node:fs";
import { join } from "node:path";
import { jsonlLog } from "./jsonl-log.mjs";
import { readJson, readJsonChecked, writeJson } from "./state-file.mjs";

export const resultsFile = (dir) => join(dir, "results.jsonl");
const KEEP_MS = 60 * 24 * 60 * 60_000;
const log = (dir) => jsonlLog(resultsFile(dir), { keepMs: KEEP_MS });

/** Appends one line (`at` added). A line that cannot be written is lost, never an error. */
export function appendResult(dir, line, { now = Date.now } = {}) {
	log(dir).append({ at: new Date(now()).toISOString(), ...line });
}

export const RESULTS = "results.jsonl";
export const KEEP_DAYS = 60;

/** Appends readings `{ check, ...fields }` (`at`: ms or text, else now); a reading with no `check` is refused. Returns how many were written. */
export function appendResults(dir, readings, now = Date.now()) {
	return log(dir).append(...readings.filter((r) => r && typeof r.check === "string").map(({ at, ...rest }) => ({ at: new Date(at ?? now).toISOString(), ...rest })));
}

/** The readings of the file, oldest first, from `sinceMs` on; a line that is not JSON is left out. */
export const readResults = (dir, sinceMs = 0) => log(dir).read().filter((r) => Date.parse(r?.at) >= sinceMs);

/** Drops the lines older than 60 days (`arg`: a time in ms, or `{ now }` giving a clock). Returns the lines kept; nothing is rewritten when none is that old. */
export function pruneResults(dir, arg = Date.now()) {
	return log(dir).prune(typeof arg === "number" ? arg : (arg?.now ?? Date.now)());
}

/** The "removals" check: `checked(r)` for each result of relief's `onChecked`, `lost(names)` for the canary, `hour()` once an hour. */
export function createRemovalsCheck({ dir, now = Date.now }) {
	// The hour's counts are kept in the settings folder, so a restart does not drop them.
	const file = join(dir, "removals-hour.json");
	let n = 0;
	let stops = 0;
	// The only reader of removals-hour.json.
	const kept = readJson(file);
	if (Number.isFinite(kept?.n) && Number.isFinite(kept?.stops)) ({ n, stops } = kept);
	const keep = () => {
		try {
			mkdirSync(dir, { recursive: true });
			writeJson(file, { n, stops });
		} catch {}
	};
	const base = { check: "removals", engine: "node" };
	return {
		checked({ rule = null, stop = false, fault = false, inputs = null, backSec = null } = {}) {
			n += 1;
			if (stop) stops += 1;
			keep();
			if (fault) appendResult(dir, { ...base, fault: true, rule, item: stop ? "program" : "folder", ...(inputs ? { inputs } : {}), ...(Number.isFinite(backSec) ? { backSec } : {}) }, { now });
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
 * The "planted-kept" check: each hourly canary run adds `{ at, check: "planted-kept", engine, planted, lost, update, hot }`
 * (`lost` a number; `update` true when the engine was updated since the last check; `hot` true when the Mac was hot
 * since the last check). A lost item adds `fault: true`. When the setting went back to `node` (the last line of this
 * check was for `rust`), one more line `{ check: "planted-kept", engine: "rust", fault: true, back: "node" }` is written.
 * Counts only, never a path. Returns the line written for the run.
 */
export function plantedKeptCheck({ dir, engine, planted, lost = 0, update = false, hot = false, now = Date.now }) {
	const before = readResults(dir).filter((r) => r.check === "planted-kept" && r.back === undefined).at(-1);
	if (engine === "node" && before?.engine === "rust") appendResult(dir, { check: "planted-kept", engine: "rust", fault: true, back: "node" }, { now });
	const line = { check: "planted-kept", engine, planted, lost, update: Boolean(update), hot: Boolean(hot), ...(lost > 0 ? { fault: true } : {}) };
	appendResult(dir, line, { now });
	return line;
}

/** How many folders the new binary could not read; a reader that throws counts as one refusal. */
function refusedCount(readFolders) {
	try {
		return readFolders().length;
	} catch {
		return 1;
	}
}

/**
 * The "update" check: after the Rust engine was built and restarted, `readFolders()` gives the folders the new binary
 * could not read. Adds one line with the commit, `asked` and, when a number is given, `boxes`: the permission boxes macOS
 * showed in the 10 minutes after the restart (permission-boxes.mjs). `boxes` is left out when it could not be read, never 0.
 * A refused folder makes it `asked: true, fault: true`. Counts only, never a path.
 */
export function updateCheck({ dir, commit, readFolders, asked = refusedCount(readFolders ?? (() => [])) > 0, boxes = null, now = Date.now }) {
	const count = Number.isInteger(boxes) && boxes >= 0 ? { boxes } : {};
	appendResult(dir, { check: "update", engine: "rust", commit, asked, ...count, ...(asked ? { fault: true } : {}) }, { now });
	return { asked };
}

export const BOX_WINDOW_MS = 10 * 60_000;
const pendingFile = (dir) => join(dir, "update-boxes.json");

/** Starts the 10-minute count of permission boxes for an update: its line is written by `settleBoxes`. */
export function beginBoxes({ dir, commit, readFolders, now = Date.now }) {
	const asked = refusedCount(readFolders) > 0;
	try {
		writeJson(pendingFile(dir), { commit, asked, at: now(), max: null });
	} catch {}
	return { asked };
}

/**
 * One look at the open count. Each call samples `read()` (a number, or null when unreadable) and keeps the most seen; once
 * 10 minutes have passed since the restart it writes the `update` line (`boxes` only when a sample was read) and ends the count.
 * Gives the finished line's `{ boxes, asked }`, or null while the window is open or nothing is pending.
 */
export function settleBoxes({ dir, read, now = Date.now }) {
	const p = readJsonChecked(pendingFile(dir)).value;
	if (!p || typeof p.at !== "number") return null;
	const seen = read();
	if (Number.isInteger(seen)) p.max = Math.max(p.max ?? 0, seen);
	if (now() - p.at < BOX_WINDOW_MS) {
		try {
			writeJson(pendingFile(dir), p);
		} catch {}
		return null;
	}
	try {
		rmSync(pendingFile(dir), { force: true });
	} catch {}
	updateCheck({ dir, commit: p.commit, asked: Boolean(p.asked), boxes: p.max, now });
	return { boxes: p.max, asked: Boolean(p.asked) };
}
