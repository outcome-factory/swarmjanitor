import { appendFileSync, mkdirSync, realpathSync, utimesSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { CACHEDIR_SIGNATURE } from "../../../src/deepfolders.mjs";
import { makeRepo, realLook } from "../rebuildables-fixtures.mjs";

// A folder with a valid cache mark, three levels deep in a separate clone, goes while space is low; a Python
// environment that carries the same mark stays.
let repo;

export default {
	// The clone is one the app does not work in; the pretended restart is after every change, so its checkout is quiet.
	ctx: () => ({ ...repo.ctx({ bootMs: Date.now() + 60_000 }), repos: repo.repos().map((r) => ({ ...r, worked: false })) }),
	look: () => realLook({ lowSpace: true }),
	plant(root) {
		repo = makeRepo({ root });
		const exclude = join(repo.repo, ".git", "info", "exclude");
		const made = (rel) => {
			const dir = join(realpathSync(repo.repo), rel);
			mkdirSync(join(dir, "x"), { recursive: true });
			writeFileSync(join(dir, "CACHEDIR.TAG"), `${CACHEDIR_SIGNATURE}\n# made by a tool\n`);
			writeFileSync(join(dir, "x", "o"), "x".repeat(2048));
			appendFileSync(exclude, `${rel}/\n`);
			// Made days ago: a file written in the last 10 minutes would keep the folder.
			const old = new Date(Date.now() - 3 * 86_400_000);
			for (const f of ["x/o", "x", "CACHEDIR.TAG", ""]) utimesSync(join(dir, f), old, old);
			return dir;
		};
		const finished = made("a/b/out-cache");
		const keep = made("a/b/venv");
		writeFileSync(join(keep, "pyvenv.cfg"), "home = /usr/bin\n");
		return { finished: { path: finished }, keep: { path: keep } };
	},
};
