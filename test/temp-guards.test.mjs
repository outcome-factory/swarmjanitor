// What no rule may remove: a folder that holds items with their own rules, Claude's folders, git copies in a test
// folder, loose lock files, and the idle days the user set.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, test } from "node:test";
import { JUDGE_KINDS, judge, useRules } from "../src/judge.mjs";
import { RULES_DIR, createRegistry, folderFinders, rulesFile } from "../src/rules.mjs";

const DAY = 86_400_000;
const made = [];
const fresh = (name) => {
	const dir = realpathSync(mkdtempSync(join(tmpdir(), `guards-${name}-`)));
	made.push(dir);
	return dir;
};
const put = (path, text = "1") => {
	mkdirSync(dirname(path), { recursive: true });
	writeFileSync(path, text);
	return path;
};
after(() => {
	useRules(null);
	for (const dir of made) rmSync(dir, { recursive: true, force: true });
});

async function rules(user = {}) {
	const settings = rulesFile(fresh("settings"));
	writeFileSync(settings, JSON.stringify(user));
	const view = await createRegistry({ dir: RULES_DIR, settings, taken: JUDGE_KINDS }).load();
	useRules(() => view);
	return view;
}

const look = () => ({ cwds: [], openPaths: [], procs: [], owners: [async () => "not mine"], lowSpace: true, protected: [] });
const goes = async (kind, item, days = 30) => (await judge(kind, { ...item, bootMs: 0, look: look(), now: Date.now() + days * DAY })).remove !== undefined;

test("temp-guards: a scratch group folder, and a folder that holds the scratch root, are never listed or removed", async () => {
	const view = await rules();
	const base = fresh("group");
	const scratch = join(base, "scratch");
	put(join(scratch, "-Users-x-proj/one/scratchpad/notes.txt"));
	mkdirSync(join(scratch, "s"));
	const listed = [];
	for (const find of folderFinders(view, { ctx: { backstopRoots: [base, scratch], scratchRoot: scratch }, only: null }).filter((f) => f.rule === "no-rule-folder")) for (const item of await find()) listed.push(item.path);
	assert.deepEqual(listed, []);
	for (const path of [join(scratch, "-Users-x-proj"), join(scratch, "s"), scratch, base]) assert.equal(await goes("no-rule-folder", { path, scratchRoot: scratch }), false, path);
});

test("temp-guards: no rule reaches Claude's config folder or what holds it", async () => {
	await rules();
	const base = fresh("cfg");
	const config = join(base, "outer/agentcfg");
	put(join(config, "projects/-x/a.jsonl"), "{}");
	const was = process.env.CLAUDE_CONFIG_DIR;
	process.env.CLAUDE_CONFIG_DIR = config;
	try {
		for (const path of [config, join(config, "projects"), join(base, "outer")]) assert.equal(await goes("no-rule-folder", { path }), false, path);
	} finally {
		if (was === undefined) delete process.env.CLAUDE_CONFIG_DIR;
		else process.env.CLAUDE_CONFIG_DIR = was;
	}
});

test("temp-guards: a test folder with a git checkout or a bare repository inside is kept", async () => {
	await rules();
	const base = fresh("tf");
	execFileSync("git", ["init", "-q", join(base, "1-run/repo")]);
	execFileSync("git", ["init", "-q", "--bare", join(base, "2-run/r.git")]);
	put(join(base, "3-run/a"));
	const item = (name) => ({ path: join(base, name), pid: 999999999, alive: () => false, open: [] });
	assert.equal(await goes("test-folders", item("1-run")), false);
	assert.equal(await goes("test-folders", item("2-run")), false);
	assert.equal(await goes("test-folders", item("3-run")), true);
});

/** The items of the folder rule `rule` over the given places. */
async function itemsOf(view, rule, ctx) {
	const out = [];
	for (const find of folderFinders(view, { ctx }).filter((f) => f.rule === rule)) for (const item of await find()) out.push(item);
	return out;
}

test("temp-guards: loose lock and process id files are kept", async () => {
	const view = await rules();
	const shared = fresh("lock");
	for (const name of ["mysql.sock.lock", "server.pid", "notes.txt"]) put(join(shared, name));
	const items = await itemsOf(view, "private-tmp-folders", { sharedTempRoot: shared, sharedTempRe: /./, skip: [] });
	const gone = [];
	for (const item of items) if (await goes("private-tmp-folders", item)) gone.push(item.name);
	assert.deepEqual(gone, ["notes.txt"]);
});

test("temp-guards: idle days set on the temp rules hold for everything in their folders", async () => {
	const days7 = { marks: { idleDays: 7 } };
	const user = { "temp-entries": days7, "private-tmp-folders": days7, "session-scratch": days7 };
	const base = fresh("days");
	const scratch = join(base, "scratch");
	const entry = join(base, "entry");
	const loose = join(scratch, "-Users-x/loose");
	for (const dir of [entry, loose]) mkdirSync(dir, { recursive: true });
	const cases = [
		["no-rule-folder", { path: entry, scratchRoot: scratch }],
		["session-scratch", { path: loose, scratchRoot: scratch, idleDays: 7, uid: process.getuid() }],
	];
	await rules(user);
	for (const [kind, item] of cases) {
		assert.equal(await goes(kind, item, 2), false, `2 days ${kind}`);
		assert.equal(await goes(kind, item, 8), true, `8 days ${kind}`);
	}
	await rules();
	for (const [kind, item] of cases) assert.equal(await goes(kind, item, 2), true, `unset ${kind}`);
});

test("temp-guards: a folder no rule matches in a temp folder waits the idle days of temp-entries", async () => {
	await rules({ "temp-entries": { marks: { idleDays: 14 } } });
	const entry = fresh("window");
	assert.equal(await goes("no-rule-folder", { path: entry }, 9), false);
	assert.equal(await goes("no-rule-folder", { path: entry }, 15), true);
});
