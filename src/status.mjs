/**
 * src/status.mjs — the status file the light Mac app reads: `status.json` in the settings folder, written whole after
 * each slow-loop walk. One row per agent (the owner reader that knew the folder: desktop, headless, board, command N;
 * null when none did), session (null when none is known) and kind (the rule that found it), with the folders in each
 * state:
 *
 *   clearable  the judge lets it go now
 *   backstop   no owner is known and it changed lately: it goes once unchanged since the last restart or for the idle days
 *   never      protected, or not safe to touch: no rule clears it
 *   kept       kept for now: its owner is alive or unread, it is in use, it holds unsaved work, its rule is off
 *
 * Each state lists at most `STATUS_LIST_MAX` folders, the first the walk saw, and `counts` gives how many it holds, so
 * the file stays small on a Mac with tens of thousands of folders:
 *
 * `alive` counts the folders kept because their owner (a session) is alive, so a reader can tell the agents that run from
 * the ones that stopped and are not cleared yet.
 *
 * `bytes` sums the sizes of the folders of each state, and `sized` counts the folders that had one. A folder left alone
 * is sized by the walk or, at low priority over later passes, by the sizing job; one inside another left-alone folder
 * is counted once, in the outer one, and counts as sized, so `sized` equals `counts` once the job has caught up.
 *
 * `why` gives, for each state, the index in `reasons` of each listed path, in the order of that state's list (null for a path with no reason), the judge's distinct reasons for the row's verdicts, so a reason several folders share is written once (added fields; a row without them is still read).
 *
 * `{ "at": <ISO time>, "rows": [{ "agent", "session", "kind", "counts": { "clearable": n, ... }, "alive", "bytes", "sized", "clearable": [paths],
 * "backstop", "never", "kept", "reasons": [text], "why": { state: [index or null] } }] }`
 */

import { closeSync, fstatSync, lstatSync, openSync, readSync, writeSync } from "node:fs";
import { join } from "node:path";
import { readJson, writeAtomic, writeJson } from "./state-file.mjs";
import { UNKNOWN, makerOf } from "./makers.mjs";
import { BACKSTOP_KEEP } from "./judge.mjs";

export const STATES = ["clearable", "backstop", "never", "kept"];

/** The most folders one state of one row lists; its count holds them all. */
export const STATUS_LIST_MAX = 20;

/** The file the Mac app reads. */
export const statusFile = (dir) => join(dir, "status.json");

/** The most characters of one recorded reason. */
const WHY_MAX = 240;

/** The judge's own reason for a verdict: a keep or a remove that says why; none when it gives only a flag. */
function reasonOf(verdict) {
	const r = typeof verdict.keep === "string" ? verdict.keep : typeof verdict.remove === "string" ? verdict.remove : null;
	return r && r.length > WHY_MAX ? `${r.slice(0, WHY_MAX - 1)}…` : r;
}

/** The state of one judge verdict. Questions 5 (protected) and 6 (safe to touch) are never cleared. */
export function stateOf(verdict) {
	if (verdict.keep === undefined || verdict.keep === null) return "clearable";
	if (verdict.question === 7 && verdict.keep === BACKSTOP_KEEP) return "backstop";
	if (verdict.question === 5 || verdict.question === 6) return "never";
	return "kept";
}

const zeros = () => Object.fromEntries(STATES.map((s) => [s, 0]));

/** The file that keeps one entry per folder across walks, beside `status.json`. */
const foldersFile = (dir) => join(dir, "status-folders.json");

/**
 * The last status per folder, kept across walks: `path -> { rule, agent, session, state, bytes, alive }`. A walk that saw
 * only some folders (a memory spell, a stop, a hand-over) merges what it saw into this, so the status is never older
 * than the last walk that reached each folder. Read from `status-folders.json`; an unreadable file is an empty store.
 */
export function loadStore(dir) {
	const store = new Map();
	// A parsed string is a copy each time: the few distinct rules, agents and reasons are shared, so 90,000 folders hold each once.
	const shared = new Map();
	const one = (v) => {
		if (typeof v !== "string") return v ?? null;
		let t = shared.get(v);
		if (t === undefined) shared.set(v, (t = v));
		return t;
	};
	// The only reader of the folders file; it streams, so it keeps its own parse.
	let fd;
	try {
		fd = openSync(foldersFile(dir), "r");
		const buf = Buffer.alloc(65536);
		let rest = "";
		const take = (line) => {
			if (!line) return;
			try {
				const e = JSON.parse(line);
				if (Array.isArray(e) && typeof e[0] === "string" && STATES.includes(e[4])) store.set(e[0], { rule: one(e[1]), agent: one(e[2]), session: one(e[3]), state: one(e[4]), bytes: Number.isFinite(e[5]) ? e[5] : null, alive: Boolean(e[6]), why: one(e[7]) });
			} catch {}
		};
		// Read in small blocks, never the whole file as one string: a big file would cost memory the engine never gives back.
		for (let n; (n = readSync(fd, buf, 0, buf.length, null)) > 0; ) {
			rest += buf.toString("utf8", 0, n);
			const lines = rest.split("\n");
			rest = lines.pop();
			for (const line of lines) take(line);
		}
		take(rest);
	} catch {}
	if (fd !== undefined) closeSync(fd);
	return store;
}

/** Writes the store whole, like the status: one line per folder, in small batches, so no big string or object is held. */
export function saveStore(dir, store) {
	const file = foldersFile(dir);
	writeAtomic(file, (fd) => {
		let batch = "";
		for (const [path, e] of store) {
			batch += `${JSON.stringify([path, e.rule, e.agent, e.session, e.state, e.bytes, e.alive ? 1 : 0, e.why ?? null])}\n`;
			if (batch.length > 65536) {
				writeSync(fd, batch);
				batch = "";
			}
		}
		if (batch) writeSync(fd, batch);
	});
}

/** Records the sizes the engine measured elsewhere (the report's listing of the biggest folders) on the folders it knows. */
export function sizeStore(store, sizes) {
	for (const [path, bytes] of sizes) {
		const e = store.get(path);
		if (e && Number.isFinite(bytes) && bytes > 0) e.bytes = bytes;
	}
}

const gone = (path) => {
	try {
		lstatSync(path);
		return false;
	} catch {
		return true;
	}
};

/**
 * Collects each slow-loop candidate's verdict (slowPass `onSeen`); `rows()` gives them grouped, sorted for a stable file.
 * With a `store`, what the walk sees is merged into it by path, and `rows({ full })` drops the folders that are gone
 * (every unseen one after a `full` walk) and groups the whole store. A folder left alone (any state but clearable) takes
 * its size from `sizes` (a Map of path to bytes the sizing job measured with du, src/sizer.mjs: the rule the space check
 * measures by), else from the store's count of the walk or the report. A folder inside another left-alone folder is counted once, in the outer
 * one. `unsized()` lists the outer left-alone folders with no du size yet.
 */
export function statusRows({ store = new Map(), sizes = new Map(), boardRoots = [] } = {}) {
	const visited = new Set();
	const isLeft = (path) => store.get(path)?.state !== undefined && store.get(path).state !== "clearable";
	// The one size rule of a folder left alone is du's (what the space check measures): the sizing job's du reading wins over
	// the walk's own count, which skips a file whose other names are outside the folder and is as old as the walk.
	const sizeOf = (path, e) => sizes.get(path) ?? (Number.isFinite(e.bytes) ? e.bytes : undefined);
	/** Whether a folder is inside another left-alone one: each is tested by its parents, so no list or sort of every path is needed. */
	const inside = (path) => {
		for (let i = path.lastIndexOf("/"); i > 0; i = path.lastIndexOf("/", i - 1)) if (isLeft(path.slice(0, i))) return true;
		return false;
	};
	return {
		seen(item, verdict) {
			if (!item.rule) return; // the canary's planted folders are no one's
			const was = store.get(item.path);
			// What names the owner: the owner reader and session of the verdict, else the folder's session id, else what an
			// earlier walk knew, else the app a known path or rule shows, else the worktree's own folder name.
			const maker = makerOf({ path: item.path, rule: item.rule, agent: verdict.agent, session: verdict.session ?? item.id, boardRoots }, { source: () => UNKNOWN });
			const agent = verdict.agent ?? was?.agent ?? (maker.agent !== UNKNOWN ? maker.agent : null);
			const session = verdict.session ?? item.id ?? was?.session ?? (maker.session !== UNKNOWN ? maker.session : null);
			const state = stateOf(verdict);
			// The size the engine already measured (a scratch walk lists it); none is guessed and none starts a walk.
			const bytes = Number.isFinite(verdict.bytes) ? verdict.bytes : (was?.bytes ?? null);
			visited.add(item.path);
			store.set(item.path, { rule: item.rule, agent, session, state, bytes, alive: state === "kept" && verdict.question === 2, why: reasonOf(verdict) });
		},
		rows({ full = false } = {}) {
			for (const [path] of store) if (!visited.has(path) && (full || gone(path))) store.delete(path);
			const byKey = new Map();
			// With no size known for any left-alone folder there is nothing to add, so no nesting is worked out.
			let anyBytes = sizes.size > 0;
			for (const e of store.values()) if (Number.isFinite(e.bytes)) anyBytes = true;
			for (const [path, e] of store) {
				const key = `${e.agent}\0${e.session}\0${e.rule}`;
				let row = byKey.get(key);
				if (!row) byKey.set(key, (row = { agent: e.agent, session: e.session, kind: e.rule, counts: zeros(), alive: 0, bytes: zeros(), sized: zeros(), ...Object.fromEntries(STATES.map((s) => [s, []])), reasons: [], why: Object.fromEntries(STATES.map((s) => [s, []])) }));
				if (e.alive) row.alive++;
				// A clearable folder counts only a size already measured; a folder left alone takes the store's, else the sizing job's,
				// and one inside another left-alone folder is sized with no bytes of its own (its outer folder holds them).
				const n = e.state === "clearable" ? (Number.isFinite(e.bytes) ? e.bytes : undefined) : !anyBytes ? undefined : inside(path) ? 0 : sizeOf(path, e);
				if (n !== undefined) {
					row.bytes[e.state] += n;
					row.sized[e.state]++;
				}
				if (row.counts[e.state]++ < STATUS_LIST_MAX) {
					row[e.state].push(path);
					let at = e.why ? row.reasons.indexOf(e.why) : -1;
					if (e.why && at < 0) at = row.reasons.push(e.why) - 1;
					row.why[e.state].push(e.why ? at : null);
				}
			}
			return [...byKey.entries()].sort(([a], [b]) => (a < b ? -1 : 1)).map(([, row]) => row);
		},
		isLeft,
		unsized: () => {
			const out = [];
			for (const [path, e] of store) if (e.state !== "clearable" && !sizes.has(path) && !inside(path)) out.push(path);
			return out;
		},
	};
}

/** The checks that write to `results.jsonl` every hour (the `check` value of their lines). */
export const HOURLY_CHECKS = Object.freeze(["finds-finished", "outside", "score", "space-view", "help", "split", "history-hour"]);
/** A check that wrote nothing for this long is named in `status.json` (`silent`). */
export const SILENT_AFTER_MS = 3 * 60 * 60_000;
const TAIL_BYTES = 1024 * 1024;

/** The hourly checks with no line in the last 3 hours of `results.jsonl` (read from its last megabyte), in the order of HOURLY_CHECKS. */
export function silentChecks(dir, now = Date.now()) {
	const seen = new Set();
	let fd;
	try {
		fd = openSync(join(dir, "results.jsonl"), "r");
		const size = fstatSync(fd).size;
		const start = Math.max(0, size - TAIL_BYTES);
		const buf = Buffer.alloc(size - start);
		readSync(fd, buf, 0, buf.length, start);
		const lines = buf.toString("utf8").split("\n");
		if (start > 0) lines.shift();
		for (const l of lines) {
			if (!l.includes('"check"')) continue;
			try {
				const r = JSON.parse(l);
				if (typeof r?.check === "string" && now - Date.parse(r.at) < SILENT_AFTER_MS) seen.add(r.check);
			} catch {}
		}
	} catch {
		// no results file: every check is silent
	} finally {
		if (fd !== undefined) closeSync(fd);
	}
	return HOURLY_CHECKS.filter((c) => !seen.has(c));
}

/** The names `status.json` holds as silent now (an empty list when none, or no file). */
export const readSilent = (dir) => (Array.isArray(readJson(statusFile(dir))?.silent) ? readJson(statusFile(dir)).silent : []);

/** Names the silent checks in `status.json` (`silent`, its last key), keeping the rest of the file. Writes only when the list changed; a missing or unreadable status is left alone. Gives the list. */
export function markSilent(dir, now = Date.now()) {
	const silent = silentChecks(dir, now);
	const cur = readJson(statusFile(dir));
	if (!cur || typeof cur !== "object" || !Array.isArray(cur.rows)) return silent;
	const { silent: old, ...rest } = cur;
	if (JSON.stringify(old ?? []) !== JSON.stringify(silent)) writeJson(statusFile(dir), silent.length ? { ...rest, silent } : rest);
	return silent;
}

/** Writes the status whole: the app never reads half a file. The names of silent checks stay until the next look. */
export function writeStatus(dir, rows, now = new Date()) {
	const file = statusFile(dir);
	const silent = readSilent(dir);
	writeJson(file, { at: now.toISOString(), rows, ...(silent.length ? { silent } : {}) });
}
