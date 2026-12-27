/**
 * src/jsonl-log.mjs — the one owner of a JSONL log: append, roll or prune, and read.
 * One error rule for every log: a line that cannot be written is lost and never an error (append gives 0), and a
 * file that cannot be read or a line that is not JSON is left out (read never throws).
 *   jsonlLog(file, { rollBytes, oldFile })  at `rollBytes` the file moves to `oldFile` (default `<file>.1`); two files at most.
 *   jsonlLog(file, { keepMs })              nothing rolls; `prune(now)` drops the lines older than `keepMs`.
 */
import { appendFileSync, mkdirSync, readFileSync, renameSync, statSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";

export function jsonlLog(file, { rollBytes = 0, oldFile = `${file}.1`, keepMs = 0 } = {}) {
	/** Appends the lines (objects) in one write; returns how many were written. */
	const append = (objects) => {
		const list = Array.isArray(objects) ? objects : [objects];
		if (!list.length) return 0;
		try {
			mkdirSync(dirname(file), { recursive: true });
			if (rollBytes) {
				try {
					if (statSync(file).size >= rollBytes) renameSync(file, oldFile);
				} catch {}
			}
			appendFileSync(file, list.map((o) => `${JSON.stringify(o)}\n`).join(""));
			return list.length;
		} catch {
			return 0;
		}
	};
	/** Every line that parses and passes `keep`, oldest first (the rolled file, then the file). */
	const read = ({ keep = () => true } = {}) => {
		const out = [];
		for (const f of rollBytes ? [oldFile, file] : [file]) {
			let text;
			try {
				text = readFileSync(f, "utf8");
			} catch {
				continue;
			}
			for (const raw of text.split("\n")) {
				try {
					const line = JSON.parse(raw);
					if (keep(line)) out.push(line);
				} catch {}
			}
		}
		return out;
	};
	/** Drops the lines whose `at` is older than `keepMs` before `now`; rewrites nothing when none is. Returns the lines kept. */
	const prune = (now = Date.now()) => {
		try {
			const lines = readFileSync(file, "utf8").split("\n").filter(Boolean);
			const keep = lines.filter((l) => {
				try {
					return Date.parse(JSON.parse(l).at) >= now - keepMs;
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
	};
	return { file, append, read, prune };
}
