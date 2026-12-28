/**
 * src/clones.mjs — the finder of the temp-clones rule: each git clone inside the session scratch root, the shared
 * /private/tmp and the user's temp folder, at any depth up to CLONE_DEPTH. The clone is the item, never the folder around
 * it: the files beside it stay. A clone is a folder with a `.git` folder of its own (a linked worktree's `.git` is a file);
 * the walk does not go into one, and skips node_modules. A clone whose remote is a folder on this Mac is judged by asking that source folder itself (src/judge.mjs `sourceHolds`). The judge's `clone` kind decides (src/judge.mjs).
 */

import { lstatSync, readFileSync, realpathSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { tempSeams } from "./temp-rules.mjs";
import { platform, within } from "./platform/index.mjs";
import { walkDirs } from "./walk.mjs";

/** The deepest level a clone is looked for (1 = right inside a root). */
const CLONE_DEPTH = 6;
/** The most folders one root's walk visits: a temp folder of tens of thousands of folders must not stall the walk. */
const CLONE_VISITS = 20_000;

/** True when `path` has a `.git` folder of its own. */
function holdsGitFolder(path) {
	try {
		return lstatSync(join(path, ".git")).isDirectory();
	} catch {
		return false;
	}
}

/** The objects folders a clone borrows from (its `objects/info/alternates`), as absolute paths; [] when it borrows none. */
function borrowedObjects(path) {
	const objects = join(path, ".git", "objects");
	try {
		return readFileSync(join(objects, "info", "alternates"), "utf8").split("\n").map((l) => l.trim()).filter((l) => l && !l.startsWith("#")).map((l) => resolve(objects, l));
	} catch {
		return [];
	}
}

/** The roots to look in: `ctx.cloneRoots` (tests), else the scratch root, the shared temp folder and the user's temp folder as the platform names them. */
function rootsOf(ctx) {
	if (Array.isArray(ctx.cloneRoots)) return ctx.cloneRoots;
	return [ctx.scratchRoot ?? platform.scratchRoot(), ctx.sharedTempRoot ?? platform.sharedTempDir(), ctx.tempRoot !== undefined ? ctx.tempRoot : platform.userTempDir()];
}

/**
 * The clones inside the roots, each `{ path, uid, execImpl, cloneRoots, quietHours, lent }`. `lent` is true when another
 * clone found here borrows its objects. A root that is not there, or whose real path is another's, adds nothing.
 */
export function findClones(ctx, marks) {
	const s = tempSeams(ctx);
	const real = [];
	for (const root of rootsOf(ctx)) {
		try {
			const r = realpathSync(root);
			if (root && !real.includes(r)) real.push(r);
		} catch {}
	}
	const clones = new Map();
	for (const root of real) {
		let visits = 0;
		walkDirs(root, {
			maxDepth: CLONE_DEPTH,
			skip: (name) => name === "node_modules" || visits++ >= CLONE_VISITS,
			visit(path) {
				if (!holdsGitFolder(path)) return true;
				clones.set(path, { path, uid: s.uid, execImpl: s.execImpl, cloneRoots: real, quietHours: marks.quietHours, lent: false });
				return false;
			},
		});
	}
	// A clone another one borrows objects from stays: the borrower reads them from it.
	const keys = new Map([...clones.keys()].map((p) => [join(p, ".git", "objects"), p]));
	for (const path of clones.keys()) {
		for (const from of borrowedObjects(path)) {
			const lender = keys.get(from) ?? [...keys].find(([o]) => within(from, o))?.[1];
			if (lender && lender !== path) clones.get(lender).lent = true;
		}
	}
	return [...clones.values()];
}
