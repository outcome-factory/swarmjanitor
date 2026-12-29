/**
 * src/rules/idle-node-modules.mjs — a `node_modules` folder in a checkout that was unchanged since the last restart or
 * for the idle days. It goes even when the checkout holds unsaved work (that work is never touched: only the folder is
 * removed), while the package file and lockfile exist and git ignores the folder and tracks nothing in it.
 *
 * It also finds a `node_modules` folder at any depth of a linked worktree or a separate clone (src/deepfolders.mjs):
 * that one goes only while space is low, after the checkout was quiet for a day, with its install record and a
 * committed, unchanged lockfile, and is kept for each reason `deepRebuildable` in the judge names.
 *
 * It runs the judge's `rebuildable` checks and keeps what is not on their idle branch; rebuildable-folders keeps what
 * is on it (for `node_modules`), so each folder has one rule. Both rules must carry the same `idleDays`.
 */

import { JUDGE_CHECKS } from "../judge.mjs";
import { fromLook, rebuildableFolders } from "../rebuildables.mjs";
import { ruleFacts } from "../facts.mjs";
import { KINDS } from "../kinds.mjs";

export default {
	...ruleFacts("idle-node-modules"),
	kind: KINDS.caches,
	find: (ctx, marks) => rebuildableFolders(ctx, marks, ["node_modules"], ["node_modules"]),
	checks: [fromLook, ...JUDGE_CHECKS.rebuildable],
	idle: (it) => (it.found.idle ? null : "its checkout changed since the last restart or within the idle days"),
};
