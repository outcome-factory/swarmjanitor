/**
 * src/atomic.mjs — the one way a state file is written whole. The data goes to a temp file beside the target and
 * the temp file is renamed over it, so a reader sees the old file or the new one, never half. When the write throws,
 * the temp file is removed and the error goes on. `data` is a string, or a function that gets `write(chunk)` and
 * calls it for each part (a large file is written a part at a time). `moveFile` is the one rename of a log that rolls.
 */

import { closeSync, openSync, renameSync, rmSync, writeSync } from "node:fs";

export function writeFileAtomic(file, data, { mode = 0o666 } = {}) {
	const tmp = `${file}.${process.pid}.tmp`;
	let fd;
	try {
		fd = openSync(tmp, "w", mode);
		const write = (chunk) => void writeSync(fd, chunk);
		if (typeof data === "function") data(write);
		else write(data);
		closeSync(fd);
		fd = undefined;
		renameSync(tmp, file);
	} catch (e) {
		if (fd !== undefined) {
			try {
				closeSync(fd);
			} catch {}
		}
		rmSync(tmp, { force: true });
		throw e;
	}
}

/** Moves `from` to `to`, the one rename outside `writeFileAtomic`. */
export function moveFile(from, to) {
	renameSync(from, to);
}
