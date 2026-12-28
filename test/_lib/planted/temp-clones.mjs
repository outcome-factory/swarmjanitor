import { mkdirSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { readProcesses } from "../../../src/proc.mjs";
import { commitMore, hostClone } from "../clones-scene.mjs";

export default {
	// No quiet hours wait: the files were written just before the judge looks.
	marks: { quietHours: 0 },
	ctx: (root) => ({ cloneRoots: [join(realpathSync(root), "scratch")], skip: [] }),
	look: async () => ({ procs: await readProcesses(), openPaths: [], cwds: [], owners: [] }),
	plant(root) {
		const scratch = join(realpathSync(root), "scratch");
		mkdirSync(join(scratch, "session", "work"), { recursive: true });
		// Finished: a clone whose only commit a host remote's branch holds, with a loose note beside it that stays.
		const finished = hostClone(join(scratch, "session", "work", "gadgets"));
		writeFileSync(join(scratch, "session", "work", "notes.txt"), "x");
		// To keep: a clone with a commit no remote branch holds.
		const keep = hostClone(join(scratch, "session", "work", "unpushed"));
		commitMore(keep);
		return { finished: { path: finished }, keep: { path: keep } };
	},
};
