/**
 * The one way a state file is written and read. A file is written to a temporary file beside it and renamed over it, so a
 * reader (the update job reads engine.json every 5 minutes) never sees half a file; when the write fails, the temporary
 * file is removed and the old file stays.
 */
import { closeSync, openSync, readFileSync, renameSync, statSync, unlinkSync, writeFileSync } from "node:fs";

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

/**
 * Writes `text` into `file` in place, on the same file, never through a rename. Only for a log that a service manager holds
 * open (a rename would leave its writer on a file that is gone); the whole text goes in one write, after a copy in a
 * temporary file beside it, so a failed write leaves the temporary copy to recover from.
 */
export function writeInPlace(file, text) {
	const copy = `${file}.${process.pid}.tmp`;
	writeFileSync(copy, text);
	writeFileSync(file, text);
	unlinkSync(copy);
}

/** Writes `data` as one JSON value and a newline; `indent` is the JSON.stringify spacing. */
export const writeJson = (file, data, { indent, ...opts } = {}) => writeText(file, `${JSON.stringify(data, null, indent)}\n`, opts);

/** A JSON object in `file` as `{ value }` (null when the file is missing), or `{ error }` with the reason when it is not a JSON object. */
export function readJsonChecked(file) {
	let text;
	try {
		text = readFileSync(file, "utf8");
	} catch {
		return { value: null };
	}
	try {
		const value = JSON.parse(text);
		return value !== null && typeof value === "object" && !Array.isArray(value) ? { value } : { error: `${file} is not a JSON object` };
	} catch (e) {
		return { error: `${file} is not JSON: ${e.message}` };
	}
}

/**
 * A reader of the JSON object in `file` that reads it again only when it changed (one stat). Each call gives null when the file is
 * as it was at the last call, else what `readJsonChecked` gives (`{ value: null }` for a missing file, `{ error }` for a bad one),
 * so the caller keeps its last good value on an error and takes its default on a null value.
 */
export function watchJsonChecked(file) {
	let stamp;
	return () => {
		let st = null;
		try {
			st = statSync(file);
		} catch {}
		const now = st ? `${st.mtimeMs}:${st.size}:${st.ino}` : "none";
		if (now === stamp) return null;
		stamp = now;
		return readJsonChecked(file);
	};
}

/** The JSON value on the first line of `file`, or null when it is missing or that line is not JSON. */
export function readJsonHead(file) {
	try {
		return JSON.parse(readFileSync(file, "utf8").split("\n")[0]);
	} catch {
		return null;
	}
}

/** The JSON value in `file`, or null when it is missing or not JSON. */
export function readJson(file) {
	try {
		return JSON.parse(readFileSync(file, "utf8"));
	} catch {
		return null;
	}
}
