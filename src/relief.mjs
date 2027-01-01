/**
 * src/relief.mjs — what each run does with the items the judge let go, in order:
 *
 *   1. every piece of waste (its owner is over, or it cannot be rebuilt), largest first, hot or cool, with no cap;
 *   2. then, only under pressure, the things kept for being rebuildable, largest first, until the pressure is back
 *      under its cool mark; the mark counts only after 1 minute back under (coolMark);
 *   3. work paused or slowed under pressure is resumed when cool; the list is kept in `paused.json`, so a start after a
 *      crash resumes what the last engine left paused or slowed.
 *
 * Anything that comes back within 10 minutes of being ended (a process with the same command started after the end,
 * a removed folder that is there again), by any rule, is respawning: for a day after it is only named (a folder: until the owner takes its path out of `respawning.json`), kept in
 * `respawning.json`. A folder too small to be worth removing is skipped by its own rule (dev-caches, under 1 MB). An act the system refused for want of permission (EACCES,
 * EPERM) is only named for a day after, kept in `denied.json`, so a restart does not try either again.
 */

import { lstatSync, mkdirSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { readJson, writeJson } from "./state-file.mjs";
import { realMb } from "./memreader.mjs";
import { errorClass } from "./metrics.mjs";

export const RELIEF = { coolHoldMs: 60_000, respawnMs: 10 * 60_000, respawnHoldMs: 24 * 60 * 60_000, deniedMs: 24 * 60 * 60_000, changedMs: 60 * 60_000, backMinBytes: 1024 * 1024 };

/** True when the folder at `path` holds at least `want` bytes; it stops counting once it has them. No link is followed. */
export function holdsBytes(path, want) {
	let bytes = 0;
	const stack = [path];
	try {
		while (stack.length) {
			const at = stack.pop();
			const st = lstatSync(at);
			bytes += st.blocks === undefined ? st.size : st.blocks * 512;
			if (bytes >= want) return true;
			if (st.isDirectory()) for (const name of readdirSync(at)) stack.push(`${at}/${name}`);
		}
	} catch {
		// gone, or unreadable inside: what was counted stands
	}
	return bytes >= want;
}

/** True when a folder is at `path` again and was made or changed at or after `since` (ms): the removed one is not still there. */
function isFolderNow(path, since = 0) {
	try {
		const st = lstatSync(path);
		return st.isDirectory() && Math.max(st.mtimeMs, st.ctimeMs, st.birthtimeMs) >= since;
	} catch {
		return false;
	}
}

/**
 * Whether a process that came back was started by its own schedule: launchd (process 1) is its parent. A program with
 * another parent that is alive in the list was started again by its owner, so it was in use. Unknown when the list does
 * not name the parent; unknown is never a fault.
 */
function startedByOwner(p, processes) {
	if (!Number.isFinite(p?.ppid) || p.ppid <= 1) return false;
	return processes.some((q) => q.pid === p.ppid);
}

/** The error codes of an act the system refuses for want of permission: trying again changes nothing. */
const DENIED = new Set(["EACCES", "EPERM"]);
/** How many folder removals one `actMany` call takes: one rm, and one write of their act lines. */
const MANY_AT_ONCE = 100;

/**
 * The cool mark: `update(hot)` with each reading; `pressed()` is true while hot and until the reading has stayed
 * under for `coolHoldMs`.
 */
export function coolMark({ now = Date.now, holdMs = RELIEF.coolHoldMs } = {}) {
	let hot = false;
	let underSince = null;
	return {
		update(h) {
			if (h) [hot, underSince] = [true, null];
			else if (hot) [hot, underSince] = [false, now()];
		},
		pressed: () => hot || (underSince !== null && now() - underSince < holdMs),
	};
}

const isFolder = (item) => typeof item.path === "string";
const keyOf = (item) => (isFolder(item) ? item.path : item.command);
const sizeOf = (item) => (isFolder(item) ? (item.verdict?.bytes ?? 0) : realMb(item) * 1024 * 1024);
const isWaste = (item) => (isFolder(item) ? item.verdict?.waste : item.waste) !== false;
const actOf = (item) => (isFolder(item) ? (item.verdict?.act ?? "remove") : item.act);
const bySize = (a, b) => sizeOf(b) - sizeOf(a);
/** The generic folder kinds a fault line may name; any other folder is just "folder", so no name of the owner's leaks. */
const FOLDER_KINDS = new Set(["node_modules", ".build", "cachedir", "swift"]);

/**
 * The last part of a folder's path as a fault line may show it: at most 40 characters of letters, digits, dot, dash
 * and underscore. A name with any other character, or one of 8 or more digits in a row (an id), gives nothing, so no
 * name of the owner's and no id leaks. Null when nothing safe is left.
 */
export function safeLast(path) {
	const last = typeof path === "string" ? path.replace(/[\\/]+$/, "").split(/[\\/]/).pop() : "";
	return last && last.length <= 40 && /^[A-Za-z0-9._-]+$/.test(last) && !/\d{8,}/.test(last) ? last : null;
}

/**
 * What the rule saw when it let an item go, as a few generic fields for a fault line: the kind (a tool server, a program,
 * or a folder kind from a short list), and the reading it judged by: a program's age in seconds, a folder's idle flag.
 * Never a path, a command or a name.
 */
function inputsOf(item, at) {
	if (isFolder(item)) {
		const name = item.deep?.kind ?? String(item.name ?? "");
		const last = safeLast(item.path);
		return { kind: FOLDER_KINDS.has(name) ? name : "folder", idle: item.verdict?.idle === true || item.found?.idle === true, ...(last ? { last } : {}) };
	}
	const age = Number.isFinite(item.started) && item.started > 0 ? Math.max(0, Math.round((at - item.started) / 1000)) : null;
	return { kind: Number.isFinite(item.copyPid) ? "tool-server" : "program", ...(age === null ? {} : { ageSec: age }) };
}

const readInputs = (v) => (v && typeof v === "object" && !Array.isArray(v) && typeof v.kind === "string" ? v : null);

function readList(file) {
	const list = readJson(file);
	return Array.isArray(list) ? list : [];
}

function writeList(file, list) {
	writeJson(file, list);
}

/**
 * `act(item)` runs one act (`item.act`: remove, end, pause, slow or resume, a resume's `was` the pauses and slows
 * it undoes) and gives its result (`removed`, `ended`, `paused`, `slowed`, `lowered`, `resumed`); a result without them did
 * nothing. `actMany(items)`, when given, removes many folders as one act and gives one such result for each, in
 * order, or `{ error }` where its delete failed. `dir` keeps the paused list and the respawning names.
 */
export function createRelief({ act, actMany = null, now = Date.now, dir = null, marks = RELIEF, log = () => {}, onBack = () => {}, onChecked = () => {} }) {
	const files = dir && { paused: join(dir, "paused.json"), respawning: join(dir, "respawning.json"), denied: join(dir, "denied.json"), endedDay: join(dir, "ended-day.json"), ended: join(dir, "ended.json") };
	if (dir) mkdirSync(dir, { recursive: true });
	// A list written before slows were kept holds pauses only.
	let paused = (files ? readList(files.paused) : []).map((p) => ({ ...p, was: Array.isArray(p.was) ? p.was : ["pause"] }));
	/** key -> when it came back. A list written before the day's hold (bare names) is dropped: it held folders that were only made again empty. */
	const respawning = new Map((files ? readList(files.respawning) : []).filter((e) => Array.isArray(e) && typeof e[0] === "string" && Number.isFinite(e[1])).map((e) => [e[0], e[1]]));
	/** Folders that came back: held with no end, until the owner takes the path out of `respawning.json`. */
	const keptFolders = new Set((files ? readList(files.respawning) : []).filter((e) => Array.isArray(e) && typeof e[0] === "string" && Number.isFinite(e[1]) && e[2] === 1).map((e) => e[0]));
	const isRespawning = (key) => {
		const at = respawning.get(key);
		if (at === undefined) return false;
		if (keptFolders.has(key) || now() - at < marks.respawnHoldMs) return true;
		respawning.delete(key);
		return false;
	};
	/** key -> when a process with that command was ended: a second end of it in a day is a fault, named and not done. */
	const endedDay = new Map((files ? readList(files.endedDay) : []).filter((e) => Array.isArray(e) && typeof e[0] === "string" && Number.isFinite(e[1])));
	const endedToday = (key) => {
		const at = endedDay.get(key);
		if (at === undefined) return false;
		if (now() - at < marks.respawnHoldMs) return true;
		endedDay.delete(key);
		return false;
	};
	/** key -> when the system refused its act for want of permission. */
	const denied = new Map((files ? readList(files.denied) : []).filter((e) => Array.isArray(e) && typeof e[0] === "string" && Number.isFinite(e[1])));
	/** key -> when its removal found it changed since it was judged: not tried again for an hour. */
	const changing = new Map();
	const isChanging = (key) => {
		const at = changing.get(key);
		if (at === undefined) return false;
		if (now() - at < marks.changedMs) return true;
		changing.delete(key);
		return false;
	};
	const isDenied = (key) => {
		const at = denied.get(key);
		if (at === undefined) return false;
		if (now() - at < marks.deniedMs) return true;
		denied.delete(key);
		return false;
	};
	/** key -> { at, folder, bytes } of what was ended or removed in the last `respawnMs`. */
	const ended = new Map((files ? readList(files.ended) : []).filter((e) => Array.isArray(e) && typeof e[0] === "string" && Number.isFinite(e[1])).map((e) => [e[0], { at: e[1], folder: e[2] === 1, bytes: Number(e[3]) || 0, rule: typeof e[4] === "string" ? e[4] : null, inputs: readInputs(e[5]) }]));
	/** Keeps the open checks across a restart, as `[key, at, folder (1 or 0), bytes, rule, inputs]`: a restart must not drop a removal whose ten minutes are still open. */
	const saveEnded = () => {
		if (files) writeList(files.ended, [...ended].map(([k, e]) => [k, e.at, e.folder ? 1 : 0, e.bytes, e.rule, e.inputs]));
	};

	const save = () => {
		if (!files) return;
		// An entry leaves once its window is over, not only when its own key is looked up again; a kept folder stays.
		for (const [k, at] of respawning) if (!keptFolders.has(k) && now() - at >= marks.respawnHoldMs) respawning.delete(k);
		for (const [k, at] of endedDay) if (now() - at >= marks.respawnHoldMs) endedDay.delete(k);
		for (const [k, at] of denied) if (now() - at >= marks.deniedMs) denied.delete(k);
		writeList(files.paused, paused);
		writeList(files.respawning, [...respawning].map(([k, at]) => (keptFolders.has(k) ? [k, at, 1] : [k, at])));
		writeList(files.denied, [...denied]);
		writeList(files.endedDay, [...endedDay]);
	};
	const cameBack = (key) => {
		const folder = ended.get(key)?.folder ?? false;
		ended.delete(key);
		respawning.set(key, now());
		if (folder) keptFolders.add(key);
		saveEnded();
		log({ relief: "respawning", name: key });
		onBack({ name: key, folder });
		save();
	};

	const one = async (item) => {
		const what = actOf(item);
		let r;
		try {
			r = (await act({ ...item, act: what })) ?? {};
		} catch (e) {
			return failed(item, what, e);
		}
		return took(item, r);
	};
	// Many folder removals as one act (`actMany`), each result handled as `one` handles its own.
	const many = async (items) => {
		let results;
		try {
			results = await actMany(items.map((item) => ({ ...item, act: "remove" })));
		} catch (e) {
			return items.map((item) => failed(item, "remove", e));
		}
		const done = items.map((item, i) => (results[i]?.error ? failed(item, "remove", results[i].error) : took(item, results[i] ?? {})));
		saveEnded();
		return done;
	};
	const failed = (item, what, e) => {
		const refused = DENIED.has(e?.code);
		// A refused act (EACCES, EPERM) is handled: named for a day and not tried again. It is no error class, so it is not sent as one.
		log({ relief: what, name: keyOf(item), error: String(e?.message ?? e), ...(refused ? { next: new Date(now() + marks.deniedMs).toISOString() } : { class: errorClass("relief", e) }) });
		if (refused) {
			denied.set(keyOf(item), now());
			save();
		}
		return false;
	};
	const took = (item, r) => {
		if (r.gone) item.gone = true;
		if (r.changed) changing.set(keyOf(item), now());
		// A slow at sight (`stays`) lasts until the process exits: it is not kept for the resume.
		if (r.paused || (r.slowed && !item.stays)) {
			const how = r.paused ? "pause" : "slow";
			const held = paused.find((p) => p.pid === item.pid && p.startKey === item.startKey);
			// `cpu`: made only for CPU heat, so it ends with the CPU spell, whatever memory does.
			if (!held) paused.push({ pid: item.pid, startKey: item.startKey, command: item.command, was: [how], ...(item.cpu ? { cpu: true } : {}) });
			else {
				if (!held.was.includes(how)) held.was.push(how);
				if (!item.cpu) delete held.cpu;
			}
			save();
		}
		if (r.ended && !isFolder(item)) {
			endedDay.set(keyOf(item), now());
			save();
		}
		if (r.removed || r.ended) ended.set(keyOf(item), { at: now(), folder: isFolder(item), bytes: r.bytes ?? sizeOf(item), rule: item.rule ?? null, inputs: inputsOf(item, now()) });
		return Boolean(r.removed || r.ended || r.paused || r.slowed || r.lowered || r.resumed);
	};
	const oneKept = async (item) => {
		const done = await one(item);
		saveEnded();
		return done;
	};

	/** Drops a hold's record only once the resume signal went out: with no process list it stays, and a later resume sends it. */
	const unhold = async (p) => {
		const req = { ...p, act: "resume", waste: true };
		const sent = await one(req);
		// A gone process has nothing to resume; a list that could not be read keeps the record for a later resume.
		if (!sent && !req.gone) return;
		paused = paused.filter((q) => q !== p);
		save();
	};

	let resuming = null;

	return {
		/**
		 * Marks as respawning what came back within `respawnMs` of its end: `processes` the fresh process list. Each removal
		 * or stop is checked once, and `onChecked({ rule, stop, back, fault })` hears it: `back` when the folder is there
		 * again and newer than its removal, or the same command runs again; `fault` when it is no scheduled start (a
		 * folder, or a program whose parent is alive and is not launchd). A check ends when it comes back, or when the
		 * 10 minutes pass with nothing back.
		 */
		observe({ processes = [] } = {}) {
			const t = now();
			const list = processes ?? [];
			const before = ended.size;
			for (const [key, e] of ended) {
				const stop = !e.folder;
				const again = stop ? list.find((p) => p.command === key && (p.started ?? 0) >= e.at) : null;
				const back = e.folder ? isFolderNow(key, e.at) : Boolean(again);
				if (back) {
					const fault = e.folder || startedByOwner(again, list);
					cameBack(key);
					onChecked({ rule: e.rule, stop, back: true, fault, inputs: e.inputs, backSec: Math.max(0, Math.round((t - e.at) / 1000)) });
				} else if (t - e.at > marks.respawnMs) {
					ended.delete(key);
					onChecked({ rule: e.rule, stop, back: false, fault: false });
				}
			}
			if (ended.size !== before) saveEnded();
		},

		/**
		 * One run over `goes`: all waste, then rebuildables while `pressed()`. Gives `{ acted, named, left }`: how many
		 * acts did something, what was only named (respawning or refused for want of permission in the last day), and
		 * the rebuildables left once cool. Once `spent()` is true no further act starts: `waiting` counts the waste not
		 * acted on, which the caller's next run brings again.
		 */
		async run(goes, { pressed = () => false, spent = () => false } = {}) {
			const named = [];
			const waste = [];
			const rebuildable = [];
			for (const item of goes) {
				// The same command ended twice in a day is a fault: it is named, never ended again, and frees nothing.
				if (!isFolder(item) && actOf(item) === "end" && endedToday(keyOf(item))) {
					log({ relief: "ended-again", name: keyOf(item), fault: "the same command came back after it was ended, and is not ended again today" });
					named.push(keyOf(item));
				} else if (isRespawning(keyOf(item)) || isDenied(keyOf(item))) named.push(keyOf(item));
				else if (isChanging(keyOf(item))) continue;
				else (isWaste(item) || actOf(item) === "pause" ? waste : rebuildable).push(item);
			}
			let acted = 0;
			let waiting = 0;
			// Folder removals go to `actMany` together, at most MANY_AT_ONCE at a time, in the same order.
			let going = [];
			const flush = async () => {
				if (!going.length) return;
				acted += (await many(going)).filter(Boolean).length;
				going = [];
			};
			for (const item of waste.sort(bySize)) {
				if (actMany && isFolder(item) && actOf(item) === "remove") {
					if (!going.length && spent()) waiting++;
					else going.push(item);
					if (going.length >= MANY_AT_ONCE) await flush();
					continue;
				}
				await flush();
				if (spent()) waiting++;
				else if (await oneKept(item)) acted++;
			}
			await flush();
			const left = [];
			for (const item of rebuildable.sort(bySize)) {
				if (left.length || spent() || !pressed()) left.push(keyOf(item));
				else if (await oneKept(item)) acted++;
			}
			return { acted, named, left, ...(waiting ? { waiting } : {}) };
		},

		/** Resumes every paused or slowed process once `pressed()` is false. One runs at a time: a call while one runs gets that one. */
		resume(pressed = () => false, { cpuHot = false } = {}) {
			if (resuming) return resuming;
			resuming = (async () => {
				// A hold made for CPU heat ends with the CPU spell, whatever memory does.
				const list = pressed() ? (cpuHot ? [] : paused.filter((p) => p.cpu)) : paused;
				for (const p of [...list]) await unhold(p);
			})().finally(() => {
				resuming = null;
			});
			return resuming;
		},

		/** Undoes each hold `protects(held)` covers: a hold an earlier run left on a process this run now protects. */
		async release(protects) {
			for (const p of paused.filter((q) => protects(q))) await unhold(p);
		},
	};
}
