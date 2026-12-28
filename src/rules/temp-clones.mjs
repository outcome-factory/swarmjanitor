/**
 * src/rules/temp-clones.mjs — a git clone in the session scratch root, the shared /private/tmp or the user's temp folder.
 * The clone is the item, found at any depth; the files beside it stay. The judge's `clone` checks decide: nothing in it
 * or its git folder changed for the quiet hours, nothing uses it, it holds no unsaved work, and every commit of every
 * branch, tag and the detached HEAD is on a branch of a remote that is a host. It goes on every run, not only when
 * space is low.
 */

import { findClones } from "../clones.mjs";
import { ruleFacts } from "../facts.mjs";
import { KINDS } from "../kinds.mjs";

export default {
	...ruleFacts("temp-clones"),
	kind: KINDS.temp,
	// quietHours: how long neither the clone's files nor its git folder may have changed.
	find: (ctx, marks) => findClones(ctx, marks),
	idle: () => null,
};
