/**
 * The one way a state file is written and read. A file is written to a temporary file beside it and renamed over it, so a
 * reader (the update job reads engine.json every 5 minutes) never sees half a file; when the write fails, the temporary
 * file is removed and the old file stays.
 */
import { closeSync, openSync, readFileSync, renameSync, unlinkSync, writeFileSync } from "node:fs";

/** Fills a temporary file through `fill(fd)`, then renames it over `file`; the temporary file is gone when anything throws. */
export function writeAtomic(file, fill, { mode = 0o666, tmp = `${file}.${process.pid}.tmp` } = {}) {
	try {
		const fd = openSync(tmp, "w", mode);
		try {
			fill(fd);
		} finally {
			closeSync(fd);
		}
		renameSync(tmp, file);
	} catch (e) {
		try {
			unlinkSync(tmp);
		} catch {}
		throw e;
	}
}

/** Writes `text` whole. */
export const writeText = (file, text, opts) => writeAtomic(file, (fd) => writeFileSync(fd, text), opts);

/** Writes `data` as one JSON value and a newline; `indent` is the JSON.stringify spacing. */
export const writeJson = (file, data, { indent, ...opts } = {}) => writeText(file, `${JSON.stringify(data, null, indent)}\n`, opts);

/** The JSON value in `file`, or null when it is missing or not JSON. */
export function readJson(file) {
	try {
		return JSON.parse(readFileSync(file, "utf8"));
	} catch {
		return null;
	}
}
