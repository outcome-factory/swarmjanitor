/**
 * src/results.mjs — `results.jsonl` in the settings folder: the one writer of the readings the proofs count. Append only,
 * one JSON line for each reading, `{ at, check, ...fields }`, kept 60 days. The hourly compare of the two engines' choices
 * is the first to write it (`check: "same-choice"`, src/choices.mjs).
 */
import { appendFileSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export const RESULTS = "results.jsonl";
export const KEEP_DAYS = 60;
const DAY_MS = 86_400_000;

/** Appends one reading. `at` is the time (ms or an ISO text); a reading with no `check` is refused. */
export function appendResults(dir, readings, now = Date.now()) {
	const lines = readings.filter((r) => r && typeof r.check === "string").map(({ at, ...rest }) => `${JSON.stringify({ at: new Date(at ?? now).toISOString(), ...rest })}\n`);
	if (lines.length) appendFileSync(join(dir, RESULTS), lines.join(""));
	return lines.length;
}

/** The readings of the file, oldest first, from `sinceMs` on; a line that is not JSON is left out. */
export function readResults(dir, sinceMs = 0) {
	let text;
	try {
		text = readFileSync(join(dir, RESULTS), "utf8");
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

/** Drops the readings older than `KEEP_DAYS`; the file is written whole beside itself and renamed over, so no line is lost to a stop. */
export function pruneResults(dir, now = Date.now()) {
	const keep = readResults(dir, now - KEEP_DAYS * DAY_MS);
	const file = join(dir, RESULTS);
	writeFileSync(`${file}.tmp`, keep.map((r) => `${JSON.stringify(r)}\n`).join(""));
	renameSync(`${file}.tmp`, file);
	return keep.length;
}
