/**
 * src/rules/private-tmp-folders.mjs — loose folders and files in the shared /private/tmp that belong to this user, never Claude's
 * scratch root or the user temp folder. They are judged as the user temp folder's entries are (the judge's `temp`
 * kind): old, unused, named by no process, and with no unpushed git work inside.
 */

import { lstatSync } from "node:fs";
import { JUDGE_CHECKS } from "../judge.mjs";
import { platform } from "../platform/index.mjs";
import { fromLook, listEntries, tempSeams } from "../temp-rules.mjs";
import { ruleFacts } from "../facts.mjs";
import { KINDS } from "../kinds.mjs";

function ownPlain(path, uid) {
	try {
		const st = lstatSync(path);
		return !st.isSymbolicLink() && st.uid === uid;
	} catch {
		return false;
	}
}

export default {
	...ruleFacts("private-tmp-folders"),
	kind: KINDS.temp,
	checks: [fromLook, ...JUDGE_CHECKS.temp],
	find(ctx, marks) {
		const seams = tempSeams(ctx);
		const found = listEntries({ ...seams, root: ctx.sharedTempRoot ?? platform.sharedTempDir(), rootRe: ctx.sharedTempRe ?? platform.SHARED_TEMP_RE, own: false, unlisted: true, idleDays: marks.idleDays });
		// The folder is every user's: only this user's own, and never a link.
		return found.filter(({ path }) => ownPlain(path, seams.uid));
	},
	idle: () => null,
};
