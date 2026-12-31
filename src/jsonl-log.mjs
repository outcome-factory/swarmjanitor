/**
 * src/jsonl-log.mjs — the one owner of a JSONL log file: append, roll and read. `history.jsonl`, `results.jsonl` and
 * `choice-facts.jsonl` all go through it, so they share one folder rule (the folder is made when missing), one roll rule
 * (past `rollBytes` the file is copied to `oldFile` and emptied in place, so a writer that holds it open goes on, so two files at most are kept), one age rule (`keepMs`: `prune` drops
 * older lines) and one error rule: a line that cannot be written is lost, never an error; a file that cannot be read or
 * a line that is not JSON is skipped.
 */

import { appendFileSync, copyFileSync, mkdirSync, readFileSync, statSync, truncateSync } from "node:fs";
import { dirname } from "node:path";
import { writeText } from "./state-file.mjs";

/**
 * The one roll rule: a log of `maxBytes` or more is copied to `oldFile` (the older copy goes) and emptied in place, so the
 * writer goes on at its start and two files at most are kept. True when it rolled; a missing or unreadable log is false.
 */
export function rotateLog(file, { maxBytes, oldFile = `${file}.1` }) {
	try {
		if (statSync(file).size < maxBytes) return false;
		copyFileSync(file, oldFile);
		truncateSync(file, 0);
		return true;
	} catch {
		return false;
	}
}

export function jsonlLog(file, { rollBytes = 0, keepMs = 0, oldFile = `${file}.1` } = {}) {
	const lines = (path) => {
		try {
			return readFileSync(path, "utf8").split("\n").filter(Boolean);
		} catch {
			return [];
		}
	};
	const parse = (text) => {
		try {
			const v = JSON.parse(text);
			// A cut-off write can leave `null` or a bare number: only an object is a log line.
			return v && typeof v === "object" && !Array.isArray(v) ? [v] : [];
		} catch {
			return [];
		}
	};
	return {
		file,
		/** Appends each object as one line. Gives how many lines were written (0 when the write failed). */
		append(...objects) {
			if (!objects.length) return 0;
			try {
				mkdirSync(dirname(file), { recursive: true });
				if (rollBytes) rotateLog(file, { maxBytes: rollBytes, oldFile });
				appendFileSync(file, objects.map((o) => `${JSON.stringify(o)}\n`).join(""));
				return objects.length;
			} catch {
				return 0;
			}
		},
		/** Every readable line of the old file and the file, oldest first. */
		read: () => [...lines(oldFile), ...lines(file)].flatMap(parse),
		/** Replaces the file with exactly these objects (the old copy is left alone). */
		write: (...objects) => writeText(file, objects.map((o) => `${JSON.stringify(o)}\n`).join("")),
		/** The same as `write` for a list of any size: a list is never passed as the arguments of one call (a long one ends in a stack error). */
		writeAll: (list) => writeText(file, list.map((o) => `${JSON.stringify(o)}\n`).join("")),
		/** Drops the lines whose `at` is older than `keepMs` before `now` (or not JSON). Gives the lines kept; nothing is rewritten when none goes. */
		prune(now = Date.now()) {
			try {
				const all = lines(file);
				const keep = all.filter((l) => parse(l).some((r) => Date.parse(r?.at) >= now - keepMs));
				if (keep.length === all.length) return keep.length;
				writeText(file, keep.length ? `${keep.join("\n")}\n` : "");
				return keep.length;
			} catch {
				return 0;
			}
		},
	};
}
