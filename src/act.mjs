/**
 * src/act.mjs — the acts, each aimed at the exact item the judge decided, and run one at a time.
 *
 *   end a process   by its id and its start time: an id the system gave to another process since is never signalled.
 *                   It is asked to stop (SIGTERM); one still running as the same process after 10 seconds is
 *                   force-ended (SIGKILL).
 *   remove a folder only while it is the folder that was judged (same inode and times), and only when a fresh check,
 *                   which asks again whether its work is saved by its kind (src/judge.mjs workSaved), still lets it go.
 *   pause, slow,    a process, by its id and its start time, through the same calls the spell paths use: SIGSTOP to
 *   lower, resume   pause, background priority (taskpolicy -b) to slow, the lowest priority (renice 20) to lower,
 *                   SIGCONT and normal priority to resume.
 *
 * `createActs()` gives the one queue every act goes through: the next act starts only when the last one has ended.
 * `logAct()` runs one act and logs it (src/report.mjs): what, why, and the space or memory it freed.
 * `realAct()` is the engine's act: each item relief gives goes through one queue and `logAct`; `realAct().many()` takes
 * many folder removals as one act, one rm for each 200 folders and their act lines written together.
 */

import { execFile } from "node:child_process";
import { lstatSync, readFileSync, unlinkSync } from "node:fs";
import { makerOf } from "./makers.mjs";
import { basename, dirname, join } from "node:path";
import { memoryReading, readTop } from "./memreader.mjs";
import { label } from "./names.mjs";
import { platform } from "./platform/index.mjs";
import { touchLease, withEngineLease } from "./engine-switch.mjs";
import { isAlive, samePid } from "./proc.mjs";
import { listDir, walkDirs } from "./walk.mjs";

/** How long a process may ignore the stop before it is force-ended. */
export const STOP_WAIT_MS = 10_000;
const POLL_MS = 250;

/** One queue: each act starts when the one before it has ended, failed or not. */
export function createActs() {
	let last = Promise.resolve();
	return {
		run(act) {
			const next = last.then(act);
			last = next.catch(() => {});
			return next;
		},
	};
}

/**
 * Ends the process `pid` that started at `startKey` (the start key of the process list the judge read).
 * `processes()` gives a fresh list in that same shape. Gives `{ ended: "stopped" | "forced" }`, or
 * `{ ended: false, why }` when the id now belongs to another process or none.
 */
export async function endProcess({ pid, startKey }, { processes, kill = (p, s) => process.kill(p, s), sleep = (ms) => new Promise((r) => setTimeout(r, ms)), waitMs = STOP_WAIT_MS, pollMs = POLL_MS, alive = isAlive } = {}) {
	// "same", "gone", or "unread" for a list that cannot be read: that is no proof the process is gone or still the same, so nothing more is sent.
	const same = async () => {
		const list = await processes();
		if (!Array.isArray(list)) return "unread";
		return samePid(list, pid, startKey) ? "same" : "gone";
	};
	const UNREAD = { ended: false, why: "the process list could not be read" };
	const first = await same();
	if (first === "unread") return UNREAD;
	if (first !== "same") return { ended: false, why: "its id now belongs to another process, or it is gone" };
	try {
		kill(pid, "SIGTERM");
	} catch (e) {
		if (e.code === "ESRCH") return { ended: "stopped" };
		throw e;
	}
	// The wait is counted in polls, never read from the clock: a clock set forward, or a Mac that slept, would end the
	// grace at once and force-end a process that was still saving its work.
	for (let waited = 0; waited < waitMs; waited += pollMs) {
		await sleep(pollMs);
		// A signal-0 call says it is gone without a process list; the list is read only while it is alive.
		if (!alive(pid)) return { ended: "stopped" };
		const now = await same();
		if (now === "unread") return UNREAD;
		if (now === "gone") return { ended: "stopped" };
	}
	try {
		kill(pid, "SIGKILL");
	} catch (e) {
		if (e.code === "ESRCH") return { ended: "stopped" };
		throw e;
	}
	return { ended: "forced" };
}

/** How long one fresh read of the processes serves the removals of a batch. */
export const FRESH_MS = 3000;

/**
 * What changes when a folder or a plain file is replaced or changed: its inode and times, for a file its device and
 * size too. Null when it cannot be read, for a link, and for another user's file.
 */
export function folderPrint(path) {
	try {
		const st = lstatSync(path);
		if (st.isDirectory()) return `${st.ino}:${st.mtimeMs}:${st.ctimeMs}`;
		return st.isFile() && st.uid === process.getuid?.() ? `file:${st.dev}:${st.ino}:${st.size}:${st.mtimeMs}:${st.ctimeMs}` : null;
	} catch {
		return null;
	}
}

const isFilePrint = (print) => print.startsWith("file:");

/** Removes a plain file while it is still the one judged. `unlink` never follows a link and takes no folder. */
function unlinkJudged(path, print) {
	if (folderPrint(path) !== print) throw new Error("it changed while it was checked");
	unlinkSync(path);
}

/**
 * Removes the folder of `item` (`{ path, check() }`, `check()` the judge's keep reason or null) when it is still
 * the folder whose print was `judged`, and its check, asked now, keeps nothing. Gives `{ removed: true, bytes }` or
 * `{ removed: false, why }`. `bytes` is the space it took just before it went: what the check counted on its walk of
 * the folder (the verdict's `bytes`), else what `size(path)` lists, asked only for a folder about to go; with neither
 * it is undefined.
 */
export async function removeFolder(item, judged, { remove = platform.removeTree, size = null, prune = pruneWorktrees } = {}) {
	const ready = await mayRemove(item, judged, { size });
	if (!ready.go) return ready.result;
	const repo = linkedRepoOf(item.path);
	if (isFilePrint(ready.before)) unlinkJudged(item.path, ready.before);
	else await remove(item.path);
	if (repo) await prune(repo);
	return ready.result;
}

/**
 * The git folder of the repository that a linked worktree at `path` belongs to (its `.git` file names
 * `<repo>/.git/worktrees/<name>`), or null when `path` is no linked worktree.
 */
function linkedRepoOf(path) {
	try {
		if (!lstatSync(join(path, ".git")).isFile()) return null;
		const dir = /^gitdir:\s*(.+?)\s*$/m.exec(readFileSync(join(path, ".git"), "utf8"))?.[1];
		const parent = dir && dirname(dir);
		return parent && basename(parent) === "worktrees" ? dirname(parent) : null;
	} catch {
		return null;
	}
}

/** `git worktree prune` in `gitDir`: drops the list entries whose folder is gone. It deletes no folder; a failure is ignored. */
function pruneWorktrees(gitDir) {
	return new Promise((done) => execFile("git", ["-C", gitDir, "worktree", "prune"], { timeout: 30_000 }, () => done()));
}

/** True when the folder is on another disk than its parent, or either cannot be read: it is not removed then. */
function isMountPoint(path) {
	try {
		// The root has no parent: it is its own.
		return dirname(path) === path || lstatSync(path).dev !== lstatSync(dirname(path)).dev;
	} catch {
		return true;
	}
}

/** True while something is at `path` (a link counts, and is not followed). */
function existsNow(path) {
	try {
		lstatSync(path);
		return true;
	} catch {
		return false;
	}
}

/**
 * removeFolder's checks without the delete: `{ go: true, before, result }` when the folder may go now (`before` its
 * print, `result` what removeFolder gives once it went), else `{ go: false, result }` with why it stays.
 */
async function mayRemove(item, judged, { size = null } = {}) {
	const before = folderPrint(item.path);
	if (before !== judged || judged == null) {
		// Gone is not a failed removal: nothing is left to remove. A folder that is there but changed is held back by relief.
		if (!existsNow(item.path)) return { go: false, result: { removed: false, gone: true, why: "it is already gone" } };
		return { go: false, result: { removed: false, changed: true, why: "it changed since it was judged, or is gone" } };
	}
	// A mount point holds another disk: removing it would walk into that disk.
	if (isMountPoint(item.path)) return { go: false, result: { removed: false, why: "kept: it is a mount point, a folder on another disk" } };
	let keep;
	let bytes;
	try {
		// The check gives the rule's keep reason, or the judge's whole verdict (`{}` when it may go).
		// `recheck` reads the processes and open files again; `check` alone answers from the walk's own look.
		const said = await (item.recheck ?? item.check)();
		keep = typeof said === "string" ? said : (said?.keep ?? null);
		if (Number.isFinite(said?.bytes)) bytes = said.bytes;
	} catch (e) {
		// The reason is plain words, never the thrown text: a check that throws keeps the folder.
		keep = "kept: the check could not finish, so it left the folder alone";
	}
	if (keep) return { go: false, result: { removed: false, why: keep } };
	if (bytes === undefined && size) bytes = await size(item.path);
	// The check reads git and the disk: the folder must still be the one it read.
	if (folderPrint(item.path) !== before) return { go: false, result: { removed: false, why: "it changed while it was checked" } };
	return { go: true, before, result: { removed: true, ...(bytes === undefined ? {} : { bytes }) } };
}

/**
 * True when a `.git` (a folder, or the file of a linked worktree) is in `path` or anywhere under it, links not followed;
 * true too when more than 20000 entries are read without an answer, as the folder is then not known to hold none.
 */
function holdsCheckout(path, budget = { left: 20000 }) {
	let found = false;
	// the entries of one folder; the walk (walk.mjs) goes into the folders, so no walk is written here
	const scan = (dir) => {
		for (const e of listDir(dir, { types: true })) {
			if (e.name === ".git" || budget.left-- <= 0) return true;
		}
		return false;
	};
	found = scan(path);
	if (!found) walkDirs(path, { maxDepth: Infinity, skip: () => found, visit: (dir) => void (found = found || scan(dir)) });
	return found;
}

/**
 * removeFolder for many folders at once (`[{ item, judged }]`): each is checked as removeFolder checks it, and those
 * that may go are deleted together by `removeMany` (one rm for each 200, src/platform/darwin.mjs), each read once
 * more just before. One `removeMany` could not delete is deleted alone by `remove`. Gives one result for each, in
 * order: removeFolder's, or `{ error }` when its delete failed.
 */
async function removeFolders(entries, { remove = platform.removeTree, removeMany = platform.removeTrees, size = null, prune = pruneWorktrees, touch = () => {} } = {}) {
	const ready = [];
	const alone = new Set();
	const pruneAfter = new Set();
	for (const [i, { item, judged }] of entries.entries()) {
		ready.push(await mayRemove(item, judged, { size }));
		touch();
		// A folder with a checkout inside goes right after its own check: a later check of the batch could take long enough
		// for work to be saved in it that the top folder's print does not show.
		// A plain file goes alone too, by unlink: `rm -rf` would take a folder swapped in at its name.
		const file = ready[i].go && isFilePrint(ready[i].before);
		if (ready[i].go && (file || holdsCheckout(item.path))) {
			alone.add(i);
			const repo = linkedRepoOf(item.path);
			try {
				if (file) unlinkJudged(item.path, ready[i].before);
				else await remove(item.path);
				if (repo) pruneAfter.add(repo);
			} catch (error) {
				ready[i] = { go: false, error };
			}
		}
	}
	// Deleted as soon as the oldest check among them is FRESH_MS old: a slow batch does not delete on an old answer.
	const going = [];
	let since = 0;
	const left = new Set();
	// Each linked worktree's repository, read before its folder goes: pruned once, after the batch.
	const repos = new Map();
	const flush = async () => {
		if (!going.length) return;
		const paths = going.splice(0);
		for (const p of paths) repos.set(p, linkedRepoOf(p));
		for (const p of await removeMany(paths)) left.add(p);
		touch();
	};
	for (const [i, r] of ready.entries()) {
		if (!r.go || alone.has(i)) continue;
		const path = entries[i].item.path;
		if (folderPrint(path) !== r.before) {
			ready[i] = { go: false, result: { removed: false, ...(existsNow(path) ? { changed: true } : { gone: true }), why: "it changed while it was checked" } };
			continue;
		}
		if (going.length && performance.now() - since >= FRESH_MS) await flush();
		// The first check may be long past: work written deep inside does not change the top folder's print, so the
		// folder's own keep check runs again just before it joins the batch.
		const started = performance.now();
		const again = await mayRemove(entries[i].item, r.before);
		touch();
		if (!again.go) ready[i] = again;
		else {
			if (!going.length) since = started;
			going.push(path);
		}
	}
	await flush();
	const out = [];
	for (const [i, r] of ready.entries()) {
		if (r.error) {
			out.push({ error: r.error });
			continue;
		}
		if (r.go && !alone.has(i) && left.has(entries[i].item.path)) {
			try {
				await remove(entries[i].item.path);
			} catch (error) {
				out.push({ error });
				continue;
			} finally {
				touch();
			}
		}
		if (r.go && repos.get(entries[i].item.path)) pruneAfter.add(repos.get(entries[i].item.path));
		out.push(r.result);
	}
	for (const repo of pruneAfter) await prune(repo);
	return out;
}

const HOLDS = ["pause", "slow", "lower", "resume"];

/**
 * Pauses, slows, lowers or resumes (`how`) the process `{ pid, startKey }` while its id still belongs to that process.
 * A resume of a slowed process (`was` holds "slow") also gives it normal priority again. Gives `{ held: true }`, or
 * `{ held: false, why }`, also when it exits before the call reaches it.
 */
export async function holdProcess({ pid, startKey, was = [] }, how, { processes, kill = (p, s) => process.kill(p, s), priority = platform.setPriority, alive = isAlive }) {
	// Most test-run processes slowed at sight exit within a second: one signal-0 call says so without a process list.
	if (!alive(pid)) return { held: false, gone: true, why: "its id now belongs to another process, or it is gone" };
	const list = await processes();
	// A list that cannot be read says nothing about the process: it is not gone.
	if (!Array.isArray(list)) return { held: false, why: "the process list could not be read" };
	if (!samePid(list, pid, startKey)) return { held: false, gone: true, why: "its id now belongs to another process, or it is gone" };
	if (!HOLDS.includes(how)) throw new Error(`no act ${how}`);
	try {
		if (how === "pause") kill(pid, "SIGSTOP");
		else if (how === "slow") await priority(pid, "background");
		else if (how === "lower") await priority(pid, "lowest");
		else {
			kill(pid, "SIGCONT");
			if (was.includes("slow")) await priority(pid, "normal");
		}
	} catch (e) {
		// It exited between the list read and the call: nothing is left to hold, and that is no failure.
		if (e?.code === "ESRCH") return { held: false, gone: true, why: "it is gone" };
		throw e;
	}
	return { held: true };
}

/** The CPU the process used at the reading judged, in percent of one core (the process list's `cpu`); null with no reading. */
const cpuOf = (proc) => (Number.isFinite(proc?.cpu) ? proc.cpu : null);

/**
 * Runs one act and gives its record to `report.act`: `{ act, subject, target, rule, why, done }`, with `freedBytes`
 * (a folder's size just before it went, null when nothing could size it: counted by its last check, or listed by `size`, one `du`, when the check counts none) or `freedMb` (a process's resident memory), or, on `end` and `pause`, `freedCpuPct` (its CPU at the reading judged, null with none), or `refused` (why it did
 * not run). `entry` is `{ act: "remove", item, judged }` for a folder (removeFolder), or `{ act, proc }` for a process:
 * `end` (endProcess), or `pause`, `slow`, `lower` or `resume` (holdProcess), with its `rule` and `why`. Gives the record.
 */
export async function logAct(entry, { report, size = platform.duBytes, freeBytes = () => platform.diskSpace().freeBytes, settleMs = 1000, footprint = null, ...opts }) {
	const { act, rule, why } = entry;
	let record;
	if (act === "remove") {
		const maker = makerOfFolder(entry);
		const [r] = await freedBytes([entry], () => removeFolder(entry.item, entry.judged, { ...opts, size }).then((x) => [x]), { freeBytes, settleMs });
		record = folderRecord(entry, r, maker);
	}
	else if (act === "end") {
		const { proc } = entry;
		// The memory it held alone, read before it ends; null when it cannot be read, never its resident size (shared pages).
		const footprintMb = await readFootprint(proc.pid, footprint);
		const r = await endProcess(proc, opts);
		record = { act, subject: "process", target: `${proc.pid} (${label(proc.command ?? "")})`, rule, why, maker: makerOf({ subject: "process", command: proc.command, rule }), done: Boolean(r.ended), freedCpuPct: cpuOf(proc), ...(r.ended ? { freedMb: footprintMb } : { refused: r.why }) };
	} else if (HOLDS.includes(act)) {
		const { proc } = entry;
		const r = await holdProcess(proc, act, opts);
		record = { act, subject: "process", target: `${proc.pid} (${label(proc.command ?? "")})`, rule, why, maker: makerOf({ subject: "process", command: proc.command, rule }), done: r.held, freedCpuPct: cpuOf(proc), ...(r.held ? {} : { refused: r.why, ...(r.gone ? { gone: true } : {}) }) };
	} else throw new Error(`no act ${act}`);
	report.act(record);
	return record;
}

/**
 * Runs `run()` (the removals of `entries`, one result for each, in order) and corrects the bytes of each removed folder of
 * cloned or hard-linked files: it lists each file in full, while the disk gets back only the blocks nothing else shares,
 * so its figure is what is left of the rise in free disk after the other folders' own bytes, never more than the listed
 * size (kept as `listedBytes`). The one place for both the single act (logAct) and the batch (one.many).
 */
async function freedBytes(entries, run, { freeBytes, settleMs }) {
	const shared = entries.map((e) => isCloneFolder(e.item.path) || holdsSharedFiles(e.item.path));
	const before = shared.includes(true) ? readFree(freeBytes) : null;
	const results = await run();
	if (before === null) return results;
	if (settleMs > 0) await new Promise((res) => setTimeout(res, settleMs));
	const after = readFree(freeBytes);
	if (after === null) return results;
	const counted = (r) => !r.error && r.removed && Number.isFinite(r.bytes);
	let left = Math.max(0, after - before - results.reduce((n, r, i) => n + (counted(r) && !shared[i] ? r.bytes : 0), 0));
	results.forEach((r, i) => {
		if (!shared[i] || !counted(r)) return;
		r.listedBytes = r.bytes;
		r.bytes = Math.min(r.bytes, left);
		left -= r.bytes;
	});
	return results;
}
/** Chrome's code-signing copies (and anything else named like them) are cloned files: they share blocks with their original. */
const isCloneFolder = (path) => String(path).split("/").some((n) => n.endsWith(".code_sign_clone"));
/** A folder holds files something else may still hold: a file with a link count above 1 (hard links), within the first 2000 entries. */
export function holdsSharedFiles(path, budget = { left: 2000 }) {
	let found = false;
	// the entries of one folder; the walk (walk.mjs) goes into the folders, so no walk is written here
	const scan = (dir) => {
		for (const e of listDir(dir, { types: true })) {
			if (budget.left-- <= 0) return false;
			if (e.isDirectory()) continue;
			try {
				if (lstatSync(join(dir, e.name)).nlink > 1) return true;
			} catch {
				// gone while it was read: nothing to count
			}
		}
		return false;
	};
	found = scan(path);
	if (!found) walkDirs(path, { maxDepth: Infinity, skip: () => found || budget.left <= 0, visit: (dir) => void (found = scan(dir)) });
	return found;
}
/** A process's private footprint in MB (macOS `top` MEM), or null when it cannot be read. `read` gives the `top` text. */
async function readFootprint(pid, read) {
	try {
		const mb = memoryReading((await (read ?? readTop)()) ?? "").byPid.get(pid);
		return Number.isFinite(mb) ? Math.round(mb) : null;
	} catch {
		return null;
	}
}
const readFree = (freeBytes) => {
	try {
		const n = freeBytes();
		return Number.isFinite(n) ? n : null;
	} catch {
		return null;
	}
};

/** The act line of the removal `entry` (logAct's), from removeFolder's result `r`. */
/** The maker of a folder entry, read from its git config: call it before the folder is removed, or the read finds nothing. */
const makerOfFolder = ({ item, rule, verdict }) => makerOf({ subject: "folder", path: item.path, rule, agent: verdict?.agent, session: verdict?.session });
const folderRecord = ({ act, item, rule, why }, r, maker) => ({ act, subject: "folder", target: item.path, rule, why, maker, done: r.removed, ...(r.removed ? { freedBytes: r.bytes ?? null, ...(r.listedBytes === undefined ? {} : { listedBytes: r.listedBytes }) } : r.gone ? { gone: true } : { refused: r.why, ...(r.changed ? { changed: true } : {}) }) });

/** What relief reads from each act's record (src/relief.mjs). */
const RESULT = { remove: "removed", end: "ended", pause: "paused", slow: "slowed", lower: "lowered", resume: "resumed" };

/**
 * The engine's act: `act(item)` for each item relief gives (src/relief.mjs), run one at a time through one queue and
 * logged by `logAct`. A folder item is `{ path, verdict, item, judged }` (the slow pass's item and its print when it
 * was judged); a process item is a process with its `act`. `name` does nothing. Gives `{ removed | ended | paused |
 * slowed | lowered | resumed: true }` when the act took (a removal with the `bytes` it freed), else `{}`. `deps` go to the acts (`processes`, and in tests
 * `kill`, `remove`, `priority`, `size`).
 */
export function realAct({ report, engineDir, ...deps }) {
	const queue = createActs();
	// With `engineDir`, each act runs under the engine lease and only while `settings.json` there names "node" (src/engine-switch.mjs).
	const gated = (run) => (engineDir ? withEngineLease(engineDir, "node", run) : run());
	const entryOf = (item) => {
		const rule = item.rule ?? "heat";
		const why = item.verdict?.remove ?? item.remove ?? item.pause ?? null;
		return item.path != null ? { act: "remove", item: item.item ?? item, judged: item.judged, rule, why, verdict: item.verdict } : { act: item.act, proc: item, rule, why };
	};
	// A removal gives the bytes it freed: relief tells a folder that grew back from one made again empty.
	const resultOf = (act, record) => (record.done ? { [RESULT[act]]: true, ...(record.freedBytes != null ? { bytes: record.freedBytes } : {}) } : record.changed ? { changed: true } : record.gone ? { gone: true } : {});
	const one = (item) => {
		if (item.act === "name") return Promise.resolve({});
		const entry = entryOf(item);
		return queue.run(() => gated(async () => resultOf(entry.act, await logAct(entry, { report, ...deps }))).then((r) => (r?.refused ? {} : r)));
	};
	// Many folder removals as one act (removeFolders): one rm for each 200, and their act lines written together. A
	// removal whose delete failed gives `{ error }`, which relief handles as the throw of a single act.
	one.many = (items) => {
		const entries = items.map(entryOf);
		return queue.run(() => gated(async () => {
			// A test's own `remove` with no `removeMany` deletes each folder alone: nothing real is deleted by the batch.
			const removeMany = deps.removeMany ?? (deps.remove ? async (paths) => paths : platform.removeTrees);
			const makers = entries.map(makerOfFolder);
			const results = await freedBytes(entries, () => removeFolders(entries, { size: platform.duBytes, ...deps, removeMany, touch: () => engineDir && touchLease(engineDir) }), { freeBytes: deps.freeBytes ?? (() => platform.diskSpace().freeBytes), settleMs: deps.settleMs ?? 1000 });
			const records = [];
			const out = results.map((r, i) => {
				if (r.error) return r;
				const record = folderRecord(entries[i], r, makers[i]);
				records.push(record);
				return resultOf("remove", record);
			});
			report.acts ? report.acts(records) : records.forEach((r) => report.act(r));
			return out;
		})).then((r) => (r?.refused ? items.map(() => ({})) : r));
	};
	return one;
}
// ci probe
