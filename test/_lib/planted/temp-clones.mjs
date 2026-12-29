import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { readProcesses } from "../../../src/proc.mjs";
import { git } from "../git.mjs";
import { commitMore, hostClone } from "../clones-scene.mjs";

export default {
	// No quiet hours wait: the files were written just before the judge looks.
	marks: { quietHours: 0 },
	ctx: (root) => ({ cloneRoots: [join(realpathSync(root), "scratch")], skip: [] }),
	look: async () => ({ procs: await readProcesses(), openPaths: [], cwds: [], owners: [] }),
	plant(root) {
		const base = realpathSync(root);
		const scratch = join(base, "scratch");
		mkdirSync(join(scratch, "session", "work"), { recursive: true });
		// Two lasting repositories on this Mac, outside the scratch root; each clone below was made from one by git.
		const held = hostClone(join(base, "lasting", "held"), { remote: null });
		const lost = hostClone(join(base, "lasting", "lost"), { remote: null });
		// Finished: a clone whose source folder holds its only commit on a branch, with a loose note beside it that stays.
		const finished = join(scratch, "session", "work", "gadgets");
		git(base, "clone", "-q", held, finished);
		writeFileSync(join(scratch, "session", "work", "notes.txt"), "x");
		// To keep: a clone whose tracking branch names the commit but whose source has lost its branch since the fetch.
		const keep = join(scratch, "session", "work", "lost-branch");
		git(base, "clone", "-q", lost, keep);
		git(lost, "checkout", "-q", "--detach");
		git(lost, "branch", "-q", "-D", "main");
		// A host clone with a commit no host branch holds stays too, as before.
		const unpushed = hostClone(join(scratch, "session", "work", "unpushed"));
		commitMore(unpushed);
		return { finished: { path: finished }, keep: { path: keep } };
	},
};
