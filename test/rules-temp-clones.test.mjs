// The temp-clones rule: a git clone in the scratch root, the shared temp folder or the user's temp folder goes, at any
// depth and on its own (the files beside it stay), once every commit is on a branch of a host remote, nothing in it is
// unsaved or in use, and it was quiet for 3 hours. One test for each reason it stays. Real files and real git under a
// made-up root that comes through ctx; the host is a made-up address, so no host is asked.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFile, execFileSync } from "node:child_process";
import { promisify } from "node:util";
import { existsSync, mkdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { folderPrint, removeFolder } from "../src/act.mjs";
import { JUDGE_KINDS, judge, useRules } from "../src/judge.mjs";
import { RULES_DIR, createRegistry, folderFinders } from "../src/rules.mjs";
import { git } from "./_lib/git.mjs";
import { commitMore, hostClone, newRoot } from "./_lib/clones-scene.mjs";

const execFileP = promisify(execFile);
const HOUR = 3_600_000;
const registry = createRegistry({ dir: RULES_DIR, taken: JUDGE_KINDS });
await registry.load();
useRules(() => registry.current());

const quiet = () => Date.now() + 4 * HOUR;
const FREE = { procs: [], openPaths: [], cwds: [], owners: undefined, lowSpace: false };

/** The rule's own finds under `root` (the one root), judged on `look` at `now`: `[{ path, v }]`. */
async function sweep(root, { look = {}, now = quiet(), marks = {}, ctx = {} } = {}) {
	const { rule, marks: base } = registry.current().rules.get("temp-clones");
	const found = await rule.find({ cloneRoots: [root], ...ctx }, { ...base, ...marks });
	const out = [];
	for (const c of found) out.push({ path: c.path, v: await judge("temp-clones", { ...c, look: { ...FREE, ...look }, now }) });
	return out;
}
const verdictOf = async (root, path, over) => (await sweep(root, over)).find((r) => r.path === path)?.v;

/** One clone at `root/<rel>` made by `hostClone`, then changed by `edit(dir)`. */
function scene(rel, edit) {
	const root = newRoot();
	const path = hostClone(join(root, rel));
	edit?.(path, root);
	return { root, path };
}

test("temp-clones: the rule loads, is on, and acts by removing", () => {
	const e = registry.current().rules.get("temp-clones");
	assert.deepEqual([e.on, e.rule.act, e.rule.subject, e.marks], [true, "remove", "folder", { quietHours: 3 }]);
});

test("temp-clones: a finished clone deeper than the first level goes in the first pass after 3 quiet hours, and the files beside it stay", async () => {
	const root = newRoot();
	const session = join(root, "session-1", "work");
	const path = hostClone(join(session, "gadgets"));
	writeFileSync(join(session, "notes.txt"), "a loose note");
	writeFileSync(join(root, "session-1", "readme.md"), "beside");
	// Inside the first 3 hours it stays; once it has been quiet for them it goes.
	assert.match((await verdictOf(root, path, { now: Date.now() + HOUR })).keep, /quiet hours/);
	const view = registry.current();
	const items = [];
	const finders = folderFinders(view, { ctx: { cloneRoots: [root], alive: () => false }, look: () => ({ ...FREE }) });
	const find = finders.find((f) => f.rule === "temp-clones");
	for (const item of await find()) items.push(item);
	assert.deepEqual(items.map((i) => i.path), [path]);
	const [item] = items;
	const real = Date.now;
	Date.now = () => real() + 4 * HOUR;
	try {
		const done = await removeFolder(item, folderPrint(item.path));
		assert.equal(done.removed, true, JSON.stringify(done));
	} finally {
		Date.now = real;
	}
	assert.equal(existsSync(path), false);
	assert.equal(existsSync(join(session, "notes.txt")), true);
	assert.equal(existsSync(join(root, "session-1", "readme.md")), true);
});

test("temp-clones: it goes with space not low, and an ignored cache folder does not keep it", async () => {
	const { root, path } = scene("c", (dir) => {
		mkdirSync(join(dir, "node_modules", "x"), { recursive: true });
		writeFileSync(join(dir, "node_modules", "x", "i.js"), "1");
	});
	assert.equal((await verdictOf(root, path, { look: { lowSpace: false } })).keep, undefined);
});

test("temp-clones: the walk finds a clone at any depth, never goes into one, and passes a linked worktree and a plain folder", async () => {
	const root = newRoot();
	const deep = hostClone(join(root, "a", "b", "c", "d", "clone"));
	hostClone(join(deep, "inner"));
	mkdirSync(join(root, "plain", "x"), { recursive: true });
	const main = hostClone(join(root, "main"));
	git(main, "worktree", "add", "-q", "-b", "side", join(root, "linked"));
	const found = (await sweep(root)).map((r) => r.path).sort();
	assert.deepEqual(found, [deep, main].sort());
});

/** A bare repository with nothing in it, outside every clone root. */
function emptySource() {
	const dir = join(newRoot("empty-"), "src.git");
	git(dirname(dir), "init", "-q", "--bare", dir);
	return dir;
}
const KEEPS = [
	["a changed file", (d) => writeFileSync(join(d, "a.txt"), "changed\n"), /changed or untracked/],
	["an untracked file", (d) => writeFileSync(join(d, "new.txt"), "n"), /changed or untracked/],
	["an ignored file that is not a known cache", (d) => (mkdirSync(join(d, "ignored")), writeFileSync(join(d, "ignored", "secret.env"), "k")), /ignored file that is not a known cache/],
	["a stashed file", (d) => (writeFileSync(join(d, "a.txt"), "s\n"), git(d, "stash", "-q")), /stashed/],
	["a commit on a local branch that no host remote branch holds", (d) => commitMore(d), /no branch of a host remote/],
	["a commit on a tag that no host remote branch holds", (d) => (commitMore(d), git(d, "tag", "v1"), git(d, "reset", "-q", "--hard", "origin/main")), /no branch of a host remote/],
	["a commit on a detached HEAD that no host remote branch holds", (d) => (git(d, "checkout", "-q", "--detach"), commitMore(d)), /no branch of a host remote/],
	["no remote", (d) => git(d, "remote", "remove", "origin"), /no remote on a host/],
	["a remote that is an empty folder on this disk", (d) => (git(d, "remote", "remove", "origin"), git(d, "remote", "add", "origin", emptySource()), git(d, "update-ref", "refs/remotes/origin/main", "HEAD")), /no branch or tag of its source/],
	["a half-done operation", (d) => writeFileSync(join(d, ".git", "MERGE_HEAD"), "0".repeat(40) + "\n"), /half done/],
	["a lock", (d) => writeFileSync(join(d, ".git", "index.lock"), ""), /lock/],
	["a linked worktree", (d, root) => git(d, "worktree", "add", "-q", "-b", "side", join(root, "elsewhere")), /linked worktree/],
	["borrowed objects", (d) => (mkdirSync(join(d, ".git", "objects", "info"), { recursive: true }), writeFileSync(join(d, ".git", "objects", "info", "alternates"), "/nowhere/objects\n")), /borrows git objects/],
];
for (const [name, edit, why] of KEEPS) {
	test(`temp-clones: it stays with ${name}`, async () => {
		const { root, path } = scene("c", edit);
		const v = await verdictOf(root, path);
		assert.match(String(v.keep), why, JSON.stringify(v));
	});
}

test("temp-clones: a clone another clone borrows its objects from stays", async () => {
	const { root, path } = scene("lender");
	const borrower = join(root, "borrower");
	git(root, "clone", "-q", "--reference", path, path, borrower);
	git(borrower, "remote", "set-url", "origin", "https://example.test/acme/gadgets.git");
	git(borrower, "update-ref", "refs/remotes/origin/main", "HEAD");
	const all = await sweep(root);
	assert.match(String(all.find((r) => r.path === path).v.keep), /another clone borrows/);
	assert.match(String(all.find((r) => r.path === borrower).v.keep), /borrows git objects/);
});

test("temp-clones: it stays while a process is inside, has a file open in it or names it", async () => {
	const { root, path } = scene("c");
	assert.match((await verdictOf(root, path, { look: { cwds: [path] } })).keep, /process is inside/);
	assert.match((await verdictOf(root, path, { look: { openPaths: [join(path, "a.txt")] } })).keep, /file open/);
	assert.match((await verdictOf(root, path, { look: { procs: [{ pid: 1, command: `node ${path}/run.js`, started: 0 }] } })).keep, /names it/);
	// A look that could not be read keeps it.
	assert.match((await verdictOf(root, path, { look: { openPaths: undefined } })).keep, /open files could not be checked/);
	assert.equal((await verdictOf(root, path)).keep, undefined);
});

test("temp-clones: it stays when its files or its git files changed within the quiet hours", async () => {
	const { root, path } = scene("c");
	assert.match((await verdictOf(root, path, { now: Date.now() + HOUR })).keep, /quiet hours/);
	const young = scene("c");
	// A file written now is younger than the quiet hours at a judge time 2 hours on; at 4 hours on it is quiet.
	writeFileSync(join(young.path, ".git", "late"), "x");
	assert.match((await verdictOf(young.root, young.path, { now: Date.now() + 2 * HOUR })).keep, /quiet hours/);
	assert.equal((await verdictOf(young.root, young.path, { now: Date.now() + 4 * HOUR })).keep, undefined);
	// The quiet hours are a mark.
	assert.equal((await verdictOf(root, path, { now: Date.now() + HOUR, marks: { quietHours: 0 } })).keep, undefined);
});

test("temp-clones: it stays in the factory's own repository folder, and outside the roots", async () => {
	const root = newRoot();
	const own = hostClone(join(root, ".outcome-factory", "clones", "x"));
	assert.match((await verdictOf(root, own)).keep, /factory keeps/);
	const out = await judge("temp-clones", { path: own, uid: process.getuid(), cloneRoots: [join(root, "elsewhere")], look: FREE, now: quiet(), execImpl: undefined });
	assert.match(out.keep, /factory keeps|not inside/);
	const stray = hostClone(join(newRoot(), "y"));
	const v = await judge("temp-clones", { path: stray, uid: process.getuid(), cloneRoots: [root], look: FREE, now: quiet() });
	assert.match(v.keep, /not inside a scratch or temp folder/);
});

test("temp-clones: a link, a linked worktree and a folder with no .git are not clones and stay", async () => {
	const root = newRoot();
	const clone = hostClone(join(root, "c"));
	symlinkSync(clone, join(root, "link"));
	git(clone, "worktree", "add", "-q", "-b", "side", join(root, "wt"));
	mkdirSync(join(root, "plain"));
	for (const path of [join(root, "link"), join(root, "wt"), join(root, "plain")]) {
		const v = await judge("temp-clones", { path, uid: process.getuid(), cloneRoots: [root], look: FREE, now: quiet() });
		assert.ok(v.keep, path);
	}
});

test("temp-clones: a clone that changes between the verdict and the removal stays", async () => {
	const { root, path } = scene("c");
	const [item] = (await registry.current().rules.get("temp-clones").rule.find({ cloneRoots: [root] }, { quietHours: 3 }));
	const real = Date.now;
	Date.now = () => real() + 4 * HOUR;
	try {
		const check = () => judge("temp-clones", { ...item, look: FREE, now: Date.now() });
		assert.equal((await check()).keep, undefined);
		const judged = folderPrint(path);
		// A change deep inside, which the folder's own print does not show: the check asked just before the removal sees it.
		mkdirSync(join(path, "deep", "er"), { recursive: true });
		writeFileSync(join(path, "deep", "er", "late.txt"), "work");
		git(path, "checkout", "-q", "--", ".");
		const done = await removeFolder({ path, check }, judged !== folderPrint(path) ? folderPrint(path) : judged);
		assert.equal(done.removed, false, JSON.stringify(done));
		assert.equal(existsSync(join(path, "deep", "er", "late.txt")), true);
	} finally {
		Date.now = real;
	}
});

test("temp-clones: a commit made after the verdict keeps the clone at the removal", async () => {
	const { root, path } = scene("c");
	const [item] = await registry.current().rules.get("temp-clones").rule.find({ cloneRoots: [root] }, { quietHours: 0 });
	const check = () => judge("temp-clones", { ...item, look: FREE, now: Date.now() + HOUR });
	assert.equal((await check()).keep, undefined);
	const judged = folderPrint(path);
	commitMore(path);
	const done = await removeFolder({ path, check }, folderPrint(path));
	assert.equal(done.removed, false, JSON.stringify(done));
	assert.ok(judged);
	assert.equal(existsSync(path), true);
	rmSync(root, { recursive: true, force: true });
});

test("temp-clones: git that cannot answer keeps the clone", async () => {
	const { root, path } = scene("c");
	const [item] = await registry.current().rules.get("temp-clones").rule.find({ cloneRoots: [root] }, { quietHours: 3 });
	const broken = async () => {
		throw new Error("git is not here");
	};
	const v = await judge("temp-clones", { ...item, execImpl: broken, look: FREE, now: quiet() });
	assert.ok(v.keep, JSON.stringify(v));
	assert.equal(execFileSync("git", ["-C", path, "rev-parse", "HEAD"], { encoding: "utf8" }).length > 0, true);
});

// ── a clone whose remote is a folder on this Mac ────────────────────────────

/** A lasting repository outside every clone root, with one commit on `main` (no remote of its own). */
function lastingSource() {
	const dir = hostClone(join(newRoot("lasting-"), "src"), { remote: null });
	return dir;
}
/** A clone of `source` under a new clone root, made by git: its tracking branch is as after a fetch. */
function cloneOf(source, rel = "c") {
	const root = newRoot();
	const path = join(root, rel);
	git(root, "clone", "-q", source, path);
	return { root, path };
}

test("temp-clones: a clone whose commits are all on a branch of its source folder goes, and the source stays as it was", async () => {
	const source = lastingSource();
	const before = git(source, "rev-parse", "main") + git(source, "status", "--porcelain");
	const { root, path } = cloneOf(source);
	assert.equal((await verdictOf(root, path)).keep, undefined);
	assert.equal(git(source, "rev-parse", "main") + git(source, "status", "--porcelain"), before);
	assert.equal(existsSync(source), true);
});

test("temp-clones: a clone whose commit is only on a tag of its source goes", async () => {
	const source = lastingSource();
	const { root, path } = cloneOf(source);
	git(source, "tag", "v1");
	git(source, "checkout", "-q", "--detach");
	git(source, "branch", "-q", "-D", "main");
	assert.equal((await verdictOf(root, path)).keep, undefined);
});

const SOURCE_KEEPS = [
	["the source deleted the branch after the fetch, though the tracking branch names the commit", (src) => (git(src, "checkout", "-q", "--detach"), git(src, "branch", "-q", "-D", "main")), /no branch or tag of its source/],
	["a commit of its own that the source does not hold", (src, dir) => commitMore(dir), /no branch or tag of its source/],
	["a source folder that is gone", (src) => rmSync(src, { recursive: true, force: true }), /source folder is gone, cannot be read/],
	["a source folder that is no git repository", (src) => rmSync(join(src, ".git"), { recursive: true, force: true }), /source folder is gone, cannot be read/],
	["a source that borrows objects from the clone", (src, dir) => (mkdirSync(join(src, ".git", "objects", "info"), { recursive: true }), writeFileSync(join(src, ".git", "objects", "info", "alternates"), `${join(dir, ".git", "objects")}\n`)), /source folder borrows git objects from it/],
	["a source that runs a command from its settings", (src) => git(src, "config", "core.sshCommand", "false"), /source folder is gone, cannot be read/],
	["unsaved work in the clone", (src, dir) => writeFileSync(join(dir, "new.txt"), "n"), /changed or untracked/],
];
for (const [name, edit, why] of SOURCE_KEEPS) {
	test(`temp-clones: a clone from a folder on this Mac stays with ${name}`, async () => {
		const source = lastingSource();
		const { root, path } = cloneOf(source);
		edit(source, path);
		const v = await verdictOf(root, path);
		assert.match(String(v.keep), why, JSON.stringify(v));
	});
}

test("temp-clones: a clone borrowing from its source keeps, and one whose source is temporary keeps", async () => {
	const source = lastingSource();
	const root = newRoot();
	git(root, "clone", "-q", "--reference", source, source, join(root, "b"));
	assert.match(String((await verdictOf(root, join(root, "b"))).keep), /borrows git objects/);
	// The source is itself a clone found in the same root.
	const a = hostClone(join(root, "a"), { remote: null });
	git(root, "clone", "-q", a, join(root, "bb"));
	const all = await sweep(root);
	assert.match(String(all.find((r) => r.path === join(root, "bb")).v.keep), /source folder is itself temporary/);
	assert.match(String(all.find((r) => r.path === a).v.keep), /no remote on a host/);
});

test("temp-clones: two clones, one made from the other, do not both go in one pass unless a lasting repository holds both", async () => {
	const lasting = lastingSource();
	const root = newRoot();
	git(root, "clone", "-q", lasting, join(root, "a"));
	git(root, "clone", "-q", join(root, "a"), join(root, "b"));
	const solo = await sweep(root);
	const go = solo.filter((r) => r.v.keep === undefined).map((r) => r.path);
	assert.deepEqual(go, [join(root, "a")], JSON.stringify(solo));
	// B also has the lasting repository as a second remote: it holds the work of both, so both go.
	git(join(root, "b"), "remote", "add", "lasting", lasting);
	const both = await sweep(root);
	assert.deepEqual(both.filter((r) => r.v.keep === undefined).map((r) => r.path).sort(), [join(root, "a"), join(root, "b")]);
});

test("temp-clones: git that cannot answer about the source keeps the clone", async () => {
	const { root, path } = cloneOf(lastingSource());
	const [item] = await registry.current().rules.get("temp-clones").rule.find({ cloneRoots: [root] }, { quietHours: 3 });
	const slow = async (cmd, args, opts) => {
		if (args.includes("--not") && args.includes("--branches")) throw new Error("no answer");
		return execFileP(cmd, args, opts);
	};
	const v = await judge("temp-clones", { ...item, execImpl: slow, look: FREE, now: quiet() });
	assert.match(String(v.keep), /no branch or tag of its source/);
	assert.equal(existsSync(path), true);
});
