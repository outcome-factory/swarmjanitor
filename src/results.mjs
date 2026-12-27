/**
 * src/results.mjs — `results.jsonl` in the settings folder: the one writer of the engine's own checks, one JSON line
 * for each reading, append only, kept 60 days. It holds counts and rule names only, never a path.
 *
 * The check "removals" (nothing in use): ten minutes after each removal or stop, was the thing used again? Each hour
 * adds `{ at, check: "removals", engine: "node", n, stops }`: `n` the removals and stops checked in the hour, `stops`
 * how many of them were programs. Each item that came back, and each lost planted item, adds
 * `{ at, check: "removals", engine: "node", fault: true, rule, item }` with `item` folder, program or planted.
 *
 * How a scheduled start differs from a use: a program that runs again with launchd (process 1) as its parent started
 * by its own schedule, and is no fault. One whose parent is a live process that is not launchd was started again by
 * its owner. A folder that is there again and newer than its removal is always a fault (relief.mjs, startedByOwner).
 */

import { appendFileSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export const resultsFile = (dir) => join(dir, "results.jsonl");
export const KEEP_MS = 60 * 24 * 60 * 60_000;

/** Appends one line (`at` added). A line that cannot be written is lost, never an error. */
export function appendResult(dir, line, { now = Date.now } = {}) {
	try {
		mkdirSync(dir, { recursive: true });
		appendFileSync(resultsFile(dir), `${JSON.stringify({ at: new Date(now()).toISOString(), ...line })}\n`);
	} catch {}
}

/** Drops the lines older than 60 days. Nothing is rewritten when none is that old. */
export function pruneResults(dir, { now = Date.now } = {}) {
	const file = resultsFile(dir);
	try {
		const lines = readFileSync(file, "utf8").split("\n").filter(Boolean);
		const keep = lines.filter((l) => {
			try {
				return Date.parse(JSON.parse(l).at) >= now() - KEEP_MS;
			} catch {
				return false;
			}
		});
		if (keep.length === lines.length) return;
		const tmp = `${file}.${process.pid}.tmp`;
		writeFileSync(tmp, keep.length ? `${keep.join("\n")}\n` : "");
		renameSync(tmp, file);
	} catch {}
}

/** The "removals" check: `checked(r)` for each result of relief's `onChecked`, `lost(names)` for the canary, `hour()` once an hour. */
export function createRemovalsCheck({ dir, now = Date.now }) {
	let n = 0;
	let stops = 0;
	const base = { check: "removals", engine: "node" };
	return {
		checked({ rule = null, stop = false, fault = false } = {}) {
			n += 1;
			if (stop) stops += 1;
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
		},
	};
}
