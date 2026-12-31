// Packages and build output that a tool can make again, at any depth of a linked worktree or a separate clone: the
// folder goes while space is low after a quiet day, only with its proof, and nothing else of the checkout is touched.
// Real git and real folders under a made-up root.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { appendFileSync, existsSync, mkdirSync, utimesSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import idle from "../src/rules/idle-node-modules.mjs";
import rebuildable from "../src/rules/rebuildable-folders.mjs";
import { CACHEDIR_SIGNATURE } from "../src/deepfolders.mjs";
import { quietLook, reasons, sweep, useRegistry } from "./_lib/caches-plant.mjs";
import { makeRepo, sh } from "./_lib/rebuildables-fixtures.mjs";

await useRegistry();

const QUIET = { bootMs: Date.now() + 60_000 }; // the pretended restart is after every change: all checkouts are quiet
const YOUNG = { bootMs: 0 }; // no restart to lean on: only the one low-space day counts
const OLD = new Date(Date.now() - 3 * 86_400_000);

/** A separate clone: the repository the app does not work in, found under a repo root. */
function clone() {
	const r = makeRepo();
	const ctx = (extra = {}) => ({ ...r.ctx(extra), repos: r.repos().map((x) => ({ ...x, worked: false })) });
	const exclude = (line) => appendFileSync(join(r.repo, ".git", "info", "exclude"), `${line}\n`);
	/** A package folder `rel` deep with its package file and lockfile committed and a finished install. */
	const pkg = (rel) => {
		const dir = join(r.repo, rel);
		mkdirSync(dir, { recursive: true });
		writeFileSync(join(dir, "package.json"), '{"name":"deep"}\n');
		writeFileSync(join(dir, "package-lock.json"), '{"lockfileVersion":3}\n');
		sh(r.repo, "add", join(rel, "package.json"), join(rel, "package-lock.json"));
		sh(r.repo, "commit", "-q", "-m", `add ${rel}`);
		const nm = join(dir, "node_modules");
		mkdirSync(join(nm, "pkg"), { recursive: true });
		writeFileSync(join(nm, "pkg", "index.js"), "x".repeat(2048));
		writeFileSync(join(nm, ".package-lock.json"), "{}\n");
		for (const f of [join(nm, "pkg", "index.js"), join(nm, "pkg"), join(nm, ".package-lock.json"), nm]) utimesSync(f, OLD, OLD);
		return { dir, nm };
	};
	return { ...r, ctx, exclude, pkg };
}

const look = (over) => quietLook(over);
const both = async (c, ctx, lk = look()) => ({ ...reasons(await sweep(idle, c.ctx(ctx), lk)), ...reasons(await sweep(rebuildable, c.ctx(ctx), lk)) });

test("deep folders: a package folder three levels deep in a separate clone goes, and the unsaved file stays", async () => {
	const c = clone();
	const { nm } = c.pkg("apps/web/ui");
	writeFileSync(join(c.repo, "draft.txt"), "unsaved\n");
	const v = reasons(await sweep(idle, c.ctx(QUIET), look()));
	assert.equal(v[nm], "remove");
	assert.ok(existsSync(join(c.repo, "draft.txt")), "the work is never touched: only the folder goes");
});

test("deep folders: a package folder in a linked worktree, below its top level, goes too", async () => {
	const c = clone();
	const wt = c.addWt("w");
	const dir = join(wt, "tools", "cli");
	mkdirSync(dir, { recursive: true });
	writeFileSync(join(dir, "package.json"), "{}\n");
	writeFileSync(join(dir, "package-lock.json"), "{}\n");
	sh(wt, "add", "tools/cli/package.json", "tools/cli/package-lock.json");
	sh(wt, "commit", "-q", "-m", "cli");
	mkdirSync(join(dir, "node_modules"), { recursive: true });
	writeFileSync(join(dir, "node_modules", ".package-lock.json"), "{}\n");
	for (const f of [join(dir, "node_modules", ".package-lock.json"), join(dir, "node_modules")]) utimesSync(f, OLD, OLD);
	const v = reasons(await sweep(idle, c.ctx(QUIET), look()));
	assert.equal(v[join(dir, "node_modules")], "remove");
});

test("deep folders: space is not low keeps it, and a checkout changed within the day keeps it", async () => {
	const c = clone();
	const { nm } = c.pkg("a/b/c");
	assert.equal((await both(c, QUIET, look({ lowSpace: false })))[nm], "no owner and space is not low");
	assert.match((await both(c, YOUNG))[nm], /changed since the last restart or within the idle days/);
});

test("deep folders: the main checkout of a repository the app works in gives it up to the deep proof", async () => {
	const c = clone();
	const { nm } = c.pkg("a/b/c");
	const worked = { ...c.ctx(QUIET), repos: c.repos().map((x) => ({ ...x, worked: true })) };
	assert.equal(reasons(await sweep(idle, worked, look()))[nm], "remove");
});

test("deep folders: no proof keeps it, even when git ignores it", async () => {
	const c = clone();
	c.exclude("plain/");
	mkdirSync(join(c.repo, "plain", "x"), { recursive: true });
	mkdirSync(join(c.repo, "no-record", "node_modules", "pkg"), { recursive: true });
	mkdirSync(join(c.repo, "no-swift", ".build"), { recursive: true });
	writeFileSync(join(c.repo, "plain", "x", "f"), "x");
	writeFileSync(join(c.repo, "no-record", "node_modules", "pkg", "f"), "x");
	writeFileSync(join(c.repo, "no-swift", ".build", "f"), "x");
	writeFileSync(join(c.repo, "plain", "CACHEDIR.TAG"), "Signature: not-the-mark\n");
	const v = await both(c, QUIET);
	assert.deepEqual(Object.keys(v), [], "a folder without a proof is not even found");
});

test("deep folders: a file git tracks in it, or a folder git does not ignore, keeps it", async () => {
	const c = clone();
	const tracked = c.pkg("t/one");
	sh(c.repo, "add", "-f", join("t/one/node_modules", "pkg", "index.js"));
	sh(c.repo, "commit", "-q", "-m", "oops");
	const unignored = c.pkg("t/two");
	writeFileSync(join(c.repo, "t", "two", ".gitignore"), "!node_modules\n");
	const v = await both(c, QUIET);
	// A tracked file makes git stop ignoring the path, so it is kept for either reason.
	assert.match(v[tracked.nm], /^(not ignored by git|git tracks files in it)$/);
	assert.equal(v[unignored.nm], "not ignored by git");
});

test("deep folders: a lockfile that is not committed and unchanged keeps it", async () => {
	const c = clone();
	const edited = c.pkg("l/edited");
	const gone = c.pkg("l/gone");
	writeFileSync(join(edited.dir, "package-lock.json"), '{"lockfileVersion":3,"edited":true}\n');
	sh(c.repo, "rm", "-q", "--cached", join("l/gone", "package-lock.json"));
	const v = await both(c, QUIET);
	assert.equal(v[edited.nm], "package file or lockfile not committed and unchanged");
	assert.equal(v[gone.nm], "package file or lockfile not committed and unchanged");
});

test("deep folders: a file changed after the install record keeps it, a tool's own cache does not count", async () => {
	const c = clone();
	const edited = c.pkg("e/edited");
	const cached = c.pkg("e/cached");
	writeFileSync(join(edited.nm, "pkg", "index.js"), "patched by hand\n");
	mkdirSync(join(cached.nm, ".cache"), { recursive: true });
	writeFileSync(join(cached.nm, ".cache", "tool.json"), "{}\n");
	const v = await both(c, QUIET);
	assert.equal(v[edited.nm], "a file in it changed after the install record was written");
	assert.equal(v[cached.nm], "remove");
});

test("deep folders: a folder that holds a git repository keeps it", async () => {
	const c = clone();
	const held = c.pkg("g/held");
	mkdirSync(join(held.nm, "vendored", ".git"), { recursive: true });
	for (const f of [join(held.nm, "vendored", ".git"), join(held.nm, "vendored"), held.nm]) utimesSync(f, OLD, OLD);
	assert.equal((await both(c, QUIET))[held.nm], "it holds a git repository");
});

test("deep folders: a Python environment keeps it, also one with a cache mark", async () => {
	const c = clone();
	c.exclude("venv-a/");
	mkdirSync(join(c.repo, "venv-a"), { recursive: true });
	writeFileSync(join(c.repo, "venv-a", "CACHEDIR.TAG"), `${CACHEDIR_SIGNATURE}\n# a cache\n`);
	writeFileSync(join(c.repo, "venv-a", "pyvenv.cfg"), "home = /usr/bin\n");
	assert.equal((await both(c, QUIET))[join(c.repo, "venv-a")], "a Python environment");
});

test("deep folders: a Swift .build folder with its package file committed goes; an uncommitted one stays", async () => {
	const c = clone();
	for (const d of ["s/ok", "s/new"]) mkdirSync(join(c.repo, d, ".build", "x"), { recursive: true });
	writeFileSync(join(c.repo, "s/ok", "Package.swift"), "// swift\n");
	sh(c.repo, "add", "s/ok/Package.swift");
	sh(c.repo, "commit", "-q", "-m", "swift");
	writeFileSync(join(c.repo, "s/new", "Package.swift"), "// swift\n");
	for (const d of ["s/ok", "s/new"]) writeFileSync(join(c.repo, d, ".build", "x", "o"), "x");
	// Built days ago: a file written in the last 10 minutes would keep the folder.
	for (const d of ["s/ok", "s/new"]) for (const f of ["x/o", "x", ""]) utimesSync(join(c.repo, d, ".build", f), OLD, OLD);
	const v = reasons(await sweep(rebuildable, c.ctx(QUIET), look()));
	assert.equal(v[join(c.repo, "s/ok/.build")], "remove");
	assert.equal(v[join(c.repo, "s/new/.build")], "package file or lockfile not committed and unchanged");
});

test("deep folders: a folder with a valid cache mark goes", async () => {
	const c = clone();
	c.exclude("out-cache/");
	mkdirSync(join(c.repo, "out-cache", "x"), { recursive: true });
	writeFileSync(join(c.repo, "out-cache", "CACHEDIR.TAG"), `${CACHEDIR_SIGNATURE}\n# made by a tool\n`);
	writeFileSync(join(c.repo, "out-cache", "x", "o"), "x");
	for (const f of ["x/o", "x", "CACHEDIR.TAG", ""]) utimesSync(join(c.repo, "out-cache", f), OLD, OLD);
	assert.equal((await both(c, QUIET))[join(c.repo, "out-cache")], "remove");
});

test("deep folders: a process in the checkout, one that runs a program from it, or a setting that names it keeps it", async () => {
	const c = clone();
	const { nm } = c.pkg("p/q");
	assert.equal((await both(c, QUIET, look({ cwds: [c.repo] })))[nm], "in use");
	const proc = { pid: 4242, uid: process.getuid(), command: join(c.repo, "p/q", "node_modules", ".bin", "serve"), args: [join(c.repo, "p/q", "node_modules", ".bin", "serve")] };
	assert.equal((await both(c, QUIET, look({ procs: [proc] })))[nm], "in use");
	const home = join(c.root, "home");
	mkdirSync(join(home, "Library", "LaunchAgents"), { recursive: true });
	writeFileSync(join(home, "Library", "LaunchAgents", "job.plist"), `<string>${c.repo}/p/q/run.sh</string>\n`);
	assert.equal((await both(c, { ...QUIET, home }))[nm], "a background job or tool server setting names the checkout");
});

test("deep folders: each folder belongs to one rule only", async () => {
	const c = clone();
	const npm = c.pkg("o/npm");
	c.exclude("tagged/");
	mkdirSync(join(c.repo, "tagged"), { recursive: true });
	writeFileSync(join(c.repo, "tagged", "CACHEDIR.TAG"), `${CACHEDIR_SIGNATURE}\n`);
	mkdirSync(join(c.repo, "o/sw", ".build"), { recursive: true });
	writeFileSync(join(c.repo, "o/sw", "Package.swift"), "//\n");
	const ctx = c.ctx(QUIET);
	const a = (await idle.find(ctx, idle.marks)).map((x) => x.path);
	const b = (await rebuildable.find(ctx, rebuildable.marks)).map((x) => x.path);
	assert.deepEqual(a, [npm.nm]);
	assert.deepEqual(b.sort(), [join(c.repo, "o/sw/.build"), join(c.repo, "tagged")].sort());
});

test("deep folders: a cache or Swift build written in the last 10 minutes keeps it", async () => {
	const c = clone();
	c.exclude("a/cache/");
	c.exclude(".build/");
	const cache = join(c.repo, "a", "cache");
	mkdirSync(cache, { recursive: true });
	writeFileSync(join(cache, "CACHEDIR.TAG"), CACHEDIR_SIGNATURE);
	const swift = join(c.repo, "b");
	mkdirSync(join(swift, ".build"), { recursive: true });
	writeFileSync(join(swift, "Package.swift"), "");
	sh(c.repo, "add", "b/Package.swift");
	sh(c.repo, "commit", "-q", "-m", "swift");
	writeFileSync(join(swift, ".build", "out"), "x");
	for (const f of [join(cache, "CACHEDIR.TAG"), cache, join(swift, ".build", "out"), join(swift, ".build")]) utimesSync(f, OLD, OLD);
	const built = [cache, join(swift, ".build")];
	const quiet = reasons(await sweep(rebuildable, c.ctx(QUIET), look()));
	assert.deepEqual(built.map((p) => quiet[p]), ["remove", "remove"]);
	const lately = new Date(Date.now() - 60_000);
	for (const p of built) {
		writeFileSync(join(p, "new"), "x");
		utimesSync(join(p, "new"), lately, lately);
	}
	const v = reasons(await sweep(rebuildable, c.ctx(QUIET), look()));
	for (const p of built) assert.match(v[p], /last 10 minutes/);
});
