/**
 * src/sizer.mjs — sizes the folders the walk left alone and did not measure, a little each pass, at low priority.
 * Sizes are kept in `sizes.json` in the settings folder (path -> bytes) so they last across restarts. Each pass sizes
 * the folders that have none yet, one niced `du -sk` each, one at a time (the many children of one parent, such as the temp folder, go to one niced `du -sk` for each batch of 25, so a cut pass keeps its progress), and stops at its time budget; a folder gone from the status is forgotten. The sizing never runs while
 * the engine is hot, so it adds no load when the Mac is busy. It has its own clock (`createSizer`), not the end of a walk:
 * on a busy Mac a walk is cut by a restart or held by hot memory for hours, and the sizing would wait as long.
 */

import { writeSync } from "node:fs";
import { dirname, join } from "node:path";
import { platform } from "./platform/index.mjs";
import { readJson, writeAtomic } from "./state-file.mjs";
import { statusRows, writeStatus } from "./status.mjs";

/**
 * The wall time one sizing pass spends, the quiet time after one before the next begins, and the wait after the engine starts.
 * A niced du on a Mac with idle cores uses a whole second of CPU for each second it runs: a live 8 s pass cost 6.4 to 9 s of CPU
 * and the sizing alone took 6.1 percent of one core over a day. 2 s is about 2 s of CPU in two minutes, 1.6 percent of a core;
 * a pass keeps its finished batches, so the sizing still reaches every folder, only over more passes.
 */
const SIZER_MARKS = { budgetMs: 2_000, gapMs: 120_000, startMs: 60_000 };

/** A parent with at least this many unsized children has them measured in batches of one du each, not one du for each child. */
const BULK_MIN = 8;
const BULK_BATCH = 25;

/** A kept size older than this is measured again (a folder that changes would otherwise keep its first size for ever), at most REFRESH_MAX folders each pass. */
const REFRESH_AGE_MS = 6 * 3_600_000;
const REFRESH_MAX = 25;

export const sizesFile = (dir) => join(dir, "sizes.json");

/** The kept sizes as a Map; empty when the file is missing or unreadable. */
export function loadSizes(dir) {
	// The only reader of sizes.json.
	const o = readJson(sizesFile(dir));
	return o && typeof o === "object" ? new Map(Object.entries(o).filter(([, n]) => Number.isFinite(n))) : new Map();
}

function saveSizes(dir, sizes) {
	const file = sizesFile(dir);
	writeAtomic(file, (fd) => {
		// Written a part at a time: one object and one string of every size cost several MB for 40,000 folders.
		let batch = "{";
		let first = true;
		for (const [path, bytes] of sizes) {
			batch += `${first ? "" : ","}${JSON.stringify(path)}:${bytes}`;
			first = false;
			if (batch.length > 65536) {
				writeSync(fd, batch);
				batch = "";
			}
		}
		writeSync(fd, `${batch}}\n`);
	});
}

/**
 * One sizing pass: measures some of `unsized` (paths), adds them to `sizes` and saves. `keep(path)` tells which known
 * sizes are still wanted. Gives how many it measured.
 */
export async function sizePass({ dir, sizes, unsized, keep, hot = () => false, now = Date.now, marks = SIZER_MARKS, many = platform.sizeMany, measure = async (p, o) => (await many([p], { lowPriority: true, ...o })).find((r) => r.path === p)?.bytes }) {
	let dropped = false;
	for (const p of [...sizes.keys()]) if (!keep(p)) dropped = sizes.delete(p) || dropped;
	let measured = 0;
	const ac = new AbortController();
	const stop = now() + marks.budgetMs;
	const timer = setTimeout(() => ac.abort(), marks.budgetMs);
	try {
		// The children of a parent that holds many (the temp folder) come from one listing of it, in the path form the
		// status keys them by (du prints each child under the parent as given); the rest are measured one by one.
		const by = new Map();
		for (const p of unsized) {
			const parent = dirname(p);
			if (by.has(parent)) by.get(parent).push(p);
			else by.set(parent, [p]);
		}
		const single = [];
		for (const [parent, list] of [...by].sort((a, b) => b[1].length - a[1].length)) {
			if (list.length < BULK_MIN) {
				single.push(...list);
				continue;
			}
			if (hot() || ac.signal.aborted || now() >= stop) break;
			// Only the children with no size are measured, a batch at a time: a pass that is cut keeps what its batches
			// finished, and the next one starts at the rest, never again at the folders already sized.
			// A size is kept under the status's own copy of the path: one cut from what du printed would hold all of that text.
			const want = new Map(list.map((p) => [p, p]));
			for (let i = 0; i < list.length; i += BULK_BATCH) {
				if (hot() || ac.signal.aborted || now() >= stop) break;
				for (const { path, bytes } of await many(list.slice(i, i + BULK_BATCH), { lowPriority: true, signal: ac.signal })) {
					const own = want.get(path);
					if (own !== undefined) {
						sizes.set(own, bytes);
						measured++;
					}
				}
			}
		}
		for (const p of single) {
			if (hot() || ac.signal.aborted || now() >= stop) break;
			const n = await measure(p, { signal: ac.signal });
			// No number is a failed read: it is asked again next pass. An empty folder is 0, a size like any other.
			if (Number.isFinite(n)) {
				sizes.set(p, n);
				measured++;
			}
		}
	} finally {
		clearTimeout(timer);
	}
	if (measured || dropped) saveSizes(dir, sizes);
	return measured;
}

/**
 * The sizing on its own clock: `tick()` starts a pass when the engine is not hot, none runs and the quiet time is over.
 * It reads the folders the walks left alone from `store` (src/status.mjs), so a walk that never ends does not stop it, and
 * writes the status file again when it measured something. `onEnd` runs after each pass. Gives the running pass, or null when none is due.
 */
export function createSizer({ dir, store, sizes = loadSizes(dir), hot = () => false, now = Date.now, marks = SIZER_MARKS, pass = sizePass, write = writeStatus, onEnd = () => {} }) {
	let running = null;
	let nextAt = now() + marks.startMs;
	// When each kept size was measured, in memory: a size loaded at start counts from the start, so a restart causes no burst.
	const born = now();
	const sizedAt = new Map();
	const ageOf = (p) => sizedAt.get(p) ?? born;
	return {
		sizes,
		tick() {
			if (running || hot() || now() < nextAt) return null;
			nextAt = now() + marks.gapMs;
			const status = statusRows({ store, sizes });
			const unsized = status.unsized();
			// The oldest kept sizes past their age join the folders with no size, so a size never stays as an old walk left it.
			const stale = [...sizes.keys()].filter((p) => status.isLeft(p) && now() - ageOf(p) >= REFRESH_AGE_MS).sort((a, b) => ageOf(a) - ageOf(b)).slice(0, REFRESH_MAX);
			if (unsized.length === 0 && stale.length === 0) return null;
			const list = [...unsized, ...stale];
			running = pass({ dir, sizes, unsized: list, keep: status.isLeft, hot, now, marks })
				.then((measured) => {
					if (measured) for (const p of list) if (sizes.has(p)) sizedAt.set(p, now());
					if (measured) write(dir, status.rows());
					return measured;
				})
				.catch(() => 0)
				.finally(() => {
					running = null;
					nextAt = now() + marks.gapMs;
					onEnd();
				});
			return running;
		},
	};
}
