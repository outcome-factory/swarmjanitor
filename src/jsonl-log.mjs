/**
 * src/jsonl-log.mjs — the one owner of a JSONL log file: append, roll and read. `history.jsonl`, `results.jsonl` and
 * `choice-facts.jsonl` all go through it, so they share one folder rule (the folder is made when missing), one roll rule
 * (past `rollBytes` the file moves to `oldFile`, so two files at most are kept), one age rule (`keepMs`: `prune` drops
 * older lines) and one error rule: a line that cannot be written is lost, never an error; a file that cannot be read or
 * a line that is not JSON is skipped.
 */

import { appendFileSync, mkdirSync, readFileSync, renameSync, statSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";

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
				return v && typeof v === "object" ? [v] : [];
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
				if (rollBytes) {
					try {
						if (statSync(file).size >= rollBytes) renameSync(file, oldFile);
					} catch {}
				}
				appendFileSync(file, objects.map((o) => `${JSON.stringify(o)}\n`).join(""));
				return objects.length;
			} catch {
				return 0;
			}
		},
		/** Every readable line of the old file and the file, oldest first. */
		read: () => [...lines(oldFile), ...lines(file)].flatMap(parse),
		/** Drops the lines whose `at` is older than `keepMs` before `now` (or not JSON). Gives the lines kept; nothing is rewritten when none goes. */
		prune(now = Date.now()) {
			try {
				const all = lines(file);
				const keep = all.filter((l) => parse(l).some((r) => Date.parse(r?.at) >= now - keepMs));
				if (keep.length === all.length) return keep.length;
				const tmp = `${file}.${process.pid}.tmp`;
				writeFileSync(tmp, keep.length ? `${keep.join("\n")}\n` : "");
				renameSync(tmp, file);
				return keep.length;
			} catch {
				return 0;
			}
		},
	};
}
