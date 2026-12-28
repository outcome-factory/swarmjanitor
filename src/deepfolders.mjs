/**
 * src/deepfolders.mjs — packages and build output that a tool can make again, wherever they sit in a checkout.
 *
 * The finder walks a checkout (never into a folder it found, a `.git` folder or a link) and names three kinds, each by
 * a proof that a tool made it: `node_modules` (its package manager's install record), a Swift `.build` folder, and a
 * folder with a valid `CACHEDIR.TAG` file. "Git ignores it" proves nothing, so a folder with no such proof is not found.
 * The checks that keep a folder are `deepKeep`'s, run by the judge; the folder is the item and nothing else of the
 * checkout is touched.
 *
 * The same rules live in rust/src/deepfolders.rs; the judge cases in test/cases are shared by both.
 */

import { lstatSync, openSync, readSync, closeSync, readdirSync, readFileSync, existsSync } from "node:fs";
import { join } from "node:path";

/** The standard mark a tool puts on a cache it can make again: the first 43 bytes of `CACHEDIR.TAG`. */
export const CACHEDIR_SIGNATURE = "Signature: 8a477f597d28d172789f06886806bc55";

/** What a package manager writes in `node_modules` when an install ends: the install record. */
export const INSTALL_RECORDS = [".package-lock.json", ".yarn-integrity", ".modules.yaml"];

/** Folders inside `node_modules` that tools keep their own caches in; a change there is not an edit of the packages. */
export const TOOL_CACHES = new Set([".cache", ".vite", ".vite-temp", ".vitest", ".tmp", ".eslintcache", ".parcel-cache", ".turbo", ".next"]);

/** How deep, and how many folders, the finder reads in one checkout. */
export const MAX_DEPTH = 8;
export const MAX_DIRS = 20_000;
/** How many entries one folder's own check reads. */
export const MAX_ENTRIES = 400_000;

/** True when `dir` holds a valid `CACHEDIR.TAG`. */
export function hasCacheTag(dir) {
	let fd;
	try {
		const tag = join(dir, "CACHEDIR.TAG");
		if (!lstatSync(tag).isFile()) return false;
		fd = openSync(tag, "r");
		const buf = Buffer.alloc(CACHEDIR_SIGNATURE.length);
		return readSync(fd, buf, 0, buf.length, 0) === buf.length && buf.toString("latin1") === CACHEDIR_SIGNATURE;
	} catch {
		return false;
	} finally {
		if (fd !== undefined) closeSync(fd);
	}
}

/** The kind of folder `name` in `dir` is by its proof, or null. `node_modules` and `.build` are named; a cache by its tag. */
export function kindOf(dir, name) {
	const path = join(dir, name);
	if (name === "node_modules") return INSTALL_RECORDS.some((r) => existsSync(join(path, r))) ? "node_modules" : null;
	if (name === ".build") return existsSync(join(dir, "Package.swift")) ? "swift" : null;
	return hasCacheTag(path) ? "cachedir" : null;
}

/**
 * The folders of the checkout at `root` that carry a proof, as `{ path, name, kind }`. `skipTop` names folders of the
 * checkout's top level that another finder owns. Stops at the depth and folder limits.
 */
export function findDeep(root, { skipTop = [], kinds = ["node_modules", "swift", "cachedir"] } = {}) {
	const out = [];
	let seen = 0;
	const walk = (dir, depth) => {
		if (depth > MAX_DEPTH || seen >= MAX_DIRS) return;
		let entries;
		try {
			entries = readdirSync(dir, { withFileTypes: true });
		} catch {
			return;
		}
		for (const e of entries) {
			if (!e.isDirectory() || e.name === ".git") continue; // a link is never followed or found
			seen++;
			if (depth === 0 && skipTop.includes(e.name)) continue;
			const kind = kindOf(dir, e.name);
			if (kind) {
				if (kinds.includes(kind)) out.push({ path: join(dir, e.name), name: e.name, kind });
				continue; // nothing inside a found folder is found again
			}
			walk(join(dir, e.name), depth + 1);
		}
	};
	walk(root, 0);
	return out;
}

/** True when `dir` holds a Python environment: its config file, or an activate script beside a `site-packages` folder. */
export function isPythonEnv(dir) {
	if (existsSync(join(dir, "pyvenv.cfg"))) return true;
	try {
		return existsSync(join(dir, "bin", "activate")) || readdirSync(join(dir, "lib")).some((n) => existsSync(join(dir, "lib", n, "site-packages")));
	} catch {
		return false;
	}
}

/**
 * Walks `dir` once. Returns `{ repo, newest }`: whether a git repository sits in it (a `.git` entry), and the newest
 * change time of a file outside the tool caches (ms), or `{ tooBig: true }` past the entry limit.
 */
export function readFolder(dir) {
	let repo = false;
	let newest = 0;
	let count = 0;
	const stack = [[dir, true]];
	while (stack.length) {
		const [cur, top] = stack.pop();
		let entries;
		try {
			entries = readdirSync(cur, { withFileTypes: true });
		} catch {
			return { unreadable: true };
		}
		for (const e of entries) {
			if (++count > MAX_ENTRIES) return { tooBig: true };
			if (e.name === ".git") repo = true;
			if (top && TOOL_CACHES.has(e.name)) continue;
			const p = join(cur, e.name);
			let st;
			try {
				st = lstatSync(p);
			} catch {
				return { unreadable: true };
			}
			newest = Math.max(newest, st.mtimeMs);
			if (st.isDirectory() && !st.isSymbolicLink()) stack.push([p, false]);
		}
	}
	return { repo, newest };
}

/** The modification time (ms) of the install record in `dir`, or null. The newest when a manager wrote several. */
export function installTime(dir) {
	let at = null;
	for (const r of INSTALL_RECORDS) {
		try {
			const t = lstatSync(join(dir, r)).mtimeMs;
			if (at === null || t > at) at = t;
		} catch {}
	}
	return at;
}

/** True when the text of a setting file names the checkout path. Unreadable files name nothing. */
export function settingNames(files, wt) {
	for (const f of files) {
		try {
			if (readFileSync(f, "utf8").includes(wt)) return f;
		} catch {}
	}
	return null;
}
