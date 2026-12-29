import { mkdirSync, realpathSync, utimesSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { makeRepo, realLook, sh } from "../rebuildables-fixtures.mjs";

// A package folder three levels deep in a separate clone, finished by an install, goes while space is low, with unsaved
// work beside it left alone; one with a file changed by hand after the install stays.
let repo;

const OLD = new Date(Date.now() - 3 * 86_400_000);

/** A package folder `rel` deep in the clone: package file and lockfile committed, a finished install. */
function plantPackage(rel) {
	const dir = join(realpathSync(repo.repo), rel);
	mkdirSync(join(dir, "node_modules", "pkg"), { recursive: true });
	writeFileSync(join(dir, "package.json"), '{"name":"deep"}\n');
	writeFileSync(join(dir, "package-lock.json"), '{"lockfileVersion":3}\n');
	sh(repo.repo, "add", join(rel, "package.json"), join(rel, "package-lock.json"));
	sh(repo.repo, "commit", "-q", "-m", `add ${rel}`);
	const nm = join(dir, "node_modules");
	writeFileSync(join(nm, "pkg", "index.js"), "x".repeat(2048));
	writeFileSync(join(nm, ".package-lock.json"), "{}\n");
	for (const f of [join(nm, "pkg", "index.js"), join(nm, "pkg"), join(nm, ".package-lock.json"), nm]) utimesSync(f, OLD, OLD);
	return nm;
}

export default {
	// The clone is one the app does not work in; the pretended restart is after every change, so its checkout is quiet.
	ctx: () => ({ ...repo.ctx({ bootMs: Date.now() + 60_000 }), repos: repo.repos().map((r) => ({ ...r, worked: false })) }),
	look: () => realLook({ lowSpace: true }),
	plant(root) {
		repo = makeRepo({ root });
		const finished = plantPackage("apps/web/ui");
		const keep = plantPackage("apps/web/api");
		writeFileSync(join(repo.repo, "draft.txt"), "unsaved\n");
		writeFileSync(join(keep, "pkg", "index.js"), "patched by hand\n");
		return { finished: { path: finished }, keep: { path: keep } };
	},
};
