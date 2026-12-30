/**
 * src/settings.mjs — the user's `settings.json` in the settings folder: the engine's settings that are not a rule's
 * switch or marks (those are rules.json). For now it holds `boards`, a list of `{ "db": <a board's records file>,
 * "worktrees": <its run worktrees folder>, "work": <optional: the folder it keeps a folder per ticket in> }`, absolute paths; the process rules that read board runs get it on
 * each fast-loop pass, and the slow loop's owner readers too (src/owners/board.mjs); `ownerCommands`, a list of
 * commands, each a list of strings with an absolute program path first, that the slow loop asks as owner readers
 * (src/owners/command.mjs); and `autoUpdate` (true or false), which only `swarmjanitor update --auto` reads (src/setup.mjs).
 * It is read again whenever it changes. A board entry that is not two absolute paths, or an owner command that is not
 * such a list, is refused
 * and named in the log; a file that is not JSON is refused and the last good settings hold.
 */

import { randomBytes } from "node:crypto";
import { closeSync, linkSync, mkdirSync, openSync, readFileSync, statSync, unlinkSync, utimesSync, writeFileSync } from "node:fs";
import { isAbsolute, join } from "node:path";
import { isAlive } from "./proc.mjs";
import { readJsonChecked, watchJsonChecked, writeJson } from "./state-file.mjs";

/** The user's settings file, in the settings folder. */
export const settingsFile = (dir) => join(dir, "settings.json");

const isBoard = (b) => b !== null && typeof b === "object" && [b.db, b.worktrees].every((p) => typeof p === "string" && isAbsolute(p));

/** The settings in `parsed`, with each refused part and why. */
function readBoards(parsed) {
	const refused = [];
	const list = parsed?.boards;
	if (list === undefined) return { boards: [], refused };
	if (!Array.isArray(list)) return { boards: [], refused: ["boards: not a list"] };
	const boards = [];
	list.forEach((b, i) => {
		if (isBoard(b)) boards.push({ db: b.db, worktrees: b.worktrees, ...(typeof b.work === "string" && isAbsolute(b.work) ? { work: b.work } : {}) });
		else refused.push(`boards[${i}]: not { db, worktrees } as absolute paths`);
	});
	return { boards, refused };
}

const isCommand = (c) => Array.isArray(c) && c.length > 0 && c.every((a) => typeof a === "string") && isAbsolute(c[0]);

/** The owner commands in `parsed`, with each refused one and why. */
function readOwnerCommands(parsed) {
	const list = parsed?.ownerCommands;
	if (list === undefined) return { ownerCommands: [], refused: [] };
	if (!Array.isArray(list)) return { ownerCommands: [], refused: ["ownerCommands: not a list"] };
	const refused = [];
	const ownerCommands = list.filter((c, i) => isCommand(c) || (refused.push(`ownerCommands[${i}]: not a list of strings with an absolute program path first`), false));
	return { ownerCommands, refused };
}

/** The settings of folder `dir`: `current()` gives `{ boards, ownerCommands? }`, read again when the file changes. */
export function createSettings(dir, { log = () => {} } = {}) {
	const file = settingsFile(dir);
	const watch = watchJsonChecked(file);
	let good = { boards: [] };
	return {
		file,
		current() {
			const r = watch();
			if (!r) return good;
			if (r.error) {
				log({ settings: "settings.json", refused: `not read, the last good settings hold: ${r.error}` });
				return good;
			}
			if (!r.value) return (good = { boards: [] });
			const { boards, refused } = readBoards(r.value);
			const commands = readOwnerCommands(r.value);
			for (const why of [...refused, ...commands.refused]) log({ settings: "settings.json", refused: why });
			return (good = commands.ownerCommands.length ? { boards, ownerCommands: commands.ownerCommands } : { boards });
		},
	};
}

export const LEASE_FILE = "act.lease";
/** A lease older than this is stale, whatever process id it holds (the id may have been given to another process). */
export const LEASE_STALE_MS = 5 * 60_000;
const LEASE_WAIT_MS = 30_000;
const LEASE_POLL_MS = 25;
const leaseFile = (dir) => join(dir, LEASE_FILE);

/** A lease whose holder is gone, or that is too old to be one act, is stale. */
const isStale = (st, holder) => Date.now() - st.mtimeMs > LEASE_STALE_MS || (Number.isInteger(holder) && holder !== process.pid && !isAlive(holder));

function takeLease(dir) {
	try {
		const fd = openSync(leaseFile(dir), "wx");
		writeFileSync(fd, `${process.pid}\n`);
		closeSync(fd);
		return true;
	} catch (e) {
		if (e.code !== "EEXIST") throw e;
	}
	// A stale lease is taken over by one taker: the claim file is named by the inode of the stale file and made with an
	// exclusive create, so of many takers one wins. The winner moves the file to a name of its own by a link and an unlink
	// (a file that turns out live is put back); the exclusive create above then decides who holds the lease.
	const mine = join(dir, `${LEASE_FILE}.stale.${process.pid}.${randomBytes(6).toString("hex")}`);
	let claim;
	try {
		const st = statSync(leaseFile(dir));
		if (!isStale(st, Number.parseInt(readFileSync(leaseFile(dir), "utf8"), 10))) return false;
		claim = join(dir, `${LEASE_FILE}.claim.${st.ino}`);
		try {
			closeSync(openSync(claim, "wx"));
		} catch (e) {
			if (e.code === "EEXIST" && Date.now() - statSync(claim).mtimeMs > LEASE_STALE_MS) unlinkSync(claim);
			return false;
		}
		linkSync(leaseFile(dir), mine);
		unlinkSync(leaseFile(dir));
		if (isStale(statSync(mine), Number.parseInt(readFileSync(mine, "utf8"), 10))) unlinkSync(mine);
		else {
			linkSync(mine, leaseFile(dir));
			unlinkSync(mine);
		}
	} catch {
		try {
			unlinkSync(mine);
		} catch {}
	}
	try {
		if (claim) unlinkSync(claim);
	} catch {}
	return false;
}

const holdsLease = (dir) => {
	try {
		return Number.parseInt(readFileSync(leaseFile(dir), "utf8"), 10) === process.pid;
	} catch {
		return false;
	}
};

/** Renews the lease of this process (its file time), so a long act is never stale. Does nothing when the lease names another process or is gone. */
export function touchLease(dir) {
	try {
		if (holdsLease(dir)) utimesSync(leaseFile(dir), new Date(), new Date());
	} catch {}
}

/** The value of `key` in `settings.json` of `dir`; undefined when the file is missing, not JSON or not an object. */
export function readSetting(dir, key) {
	return readJsonChecked(settingsFile(dir)).value?.[key];
}

/**
 * Runs `fn` under the lease when `settings.json` of `dir` names `engine` now (`null` asks for no such check). Gives `fn`'s result, or
 * `{ refused: true, why }` when the setting names the other engine or the lease stays held for `waitMs`.
 */
/** The engine a setting value names: "node" or "rust" exactly; a missing value (or file) is the default, any other value is "node" (it never starts the Rust engine by a typo). */
const DEFAULT_ENGINE = "rust";
export const engineNamed = (value) => (value === undefined || value === null ? DEFAULT_ENGINE : value === "rust" ? "rust" : "node");

export async function withEngineLease(dir, engine, fn, { waitMs = LEASE_WAIT_MS, sleep = (ms) => new Promise((r) => setTimeout(r, ms)) } = {}) {
	mkdirSync(dir, { recursive: true });
	let waited = 0;
	while (!takeLease(dir)) {
		if (waited >= waitMs) return { refused: true, why: "another act holds the lease" };
		await sleep(LEASE_POLL_MS);
		waited += LEASE_POLL_MS;
	}
	try {
		const named = engineNamed(readSetting(dir, "engine"));
		if (engine !== null && named !== engine) return { refused: true, why: `the engine setting names ${named}, not ${engine}` };
		return await fn();
	} finally {
		// Only a lease that still names this process: another engine may hold the file now.
		try {
			if (holdsLease(dir)) unlinkSync(leaseFile(dir));
		} catch {}
	}
}

/**
 * The one write of `settings.json`: under the lease, reads the file (a missing one is `{}`), gives the object to
 * `edit(object)` (it changes it in place and may return false for no change), and replaces the file by a rename. Every other
 * key stays. Gives `{ changed }`; throws for a file that is not a JSON object (it is never overwritten) or a lease held too long.
 */
export async function writeSettings(dir, edit, opts) {
	const file = settingsFile(dir);
	const done = await withEngineLease(dir, null, () => {
		const read = readJsonChecked(file);
		if (read.error) throw new Error(`settings.json is not ${read.error.includes("is not JSON:") ? "JSON" : "a JSON object"}: it is left as it is`);
		const parsed = read.value ?? {};
		if (edit(parsed) === false) return { changed: false };
		writeJson(file, parsed, { indent: "\t" });
		return { changed: true };
	}, opts);
	if (done.refused) throw new Error(done.why);
	return done;
}

/**
 * `writeSettings` for a caller that cannot wait (the update job is synchronous): it takes the lease once and never waits.
 * Gives `{ changed }`; throws when the lease is held by another act, or for a file that is not a JSON object.
 */
export function writeSettingsSync(dir, edit) {
	mkdirSync(dir, { recursive: true });
	if (!takeLease(dir)) throw new Error("another act holds the lease");
	try {
		const read = readJsonChecked(settingsFile(dir));
		if (read.error) throw new Error(`settings.json is not ${read.error.includes("is not JSON:") ? "JSON" : "a JSON object"}: it is left as it is`);
		const parsed = read.value ?? {};
		if (edit(parsed) === false) return { changed: false };
		writeJson(settingsFile(dir), parsed, { indent: "\t" });
		return { changed: true };
	} finally {
		try {
			if (holdsLease(dir)) unlinkSync(leaseFile(dir));
		} catch {}
	}
}
