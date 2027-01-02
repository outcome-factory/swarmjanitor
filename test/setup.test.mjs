// `swarmjanitor setup`, `retire` and `update` against a made-up home folder: every file and job they write or remove,
// and a second run that changes nothing. launchctl, npm (retire only), git and the app quitter are fakes; nothing reaches the Mac.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, readlinkSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { jobPlist, rustJobPlist } from "../src/platform/darwin.mjs";
import { claudeSettingsPath, ensurePrograms, ensureRustJob, hookCommand, keptPath, notifyProblems, OLD, refreshEngineJob, refreshUpdateJob, retire, rustBuildCommand, RUST_WALK_LIMIT_MS, setup, update } from "../src/setup.mjs";
import { MARKS } from "../src/engine.mjs";

const BIN = fileURLToPath(new URL("../bin/swarmjanitor.mjs", import.meta.url));
const dry = () => null;
const NODE = "/opt/made-up/bin/node";
const SCRIPT = "/opt/made-up/swarmjanitor/bin/swarmjanitor.mjs";
const OLD_HOOK = "[ -x '/opt/old/node' ] && [ -f '/opt/old/tp/scripts/claude-leftovers-cleanup.mjs' ] && '/opt/old/node' '/opt/old/tp/scripts/claude-leftovers-cleanup.mjs' session-start; exit 0";
const OLD_END_HOOK = "[ -x '/opt/old/node' ] && [ -f '/opt/old/tp/scripts/claude-leftovers-cleanup.mjs' ] && '/opt/old/node' '/opt/old/tp/scripts/claude-leftovers-cleanup.mjs' session-end; exit 0";
const OTHER_HOOK = { type: "command", command: "/opt/made-up/other-tool --hook" };

const newHome = () => mkdtempSync(join(tmpdir(), "home-"));
const write = (file, text) => {
	mkdirSync(join(file, ".."), { recursive: true });
	writeFileSync(file, typeof text === "string" ? text : `${JSON.stringify(text, null, 2)}\n`);
};
const json = (file) => JSON.parse(readFileSync(file, "utf8"));
const agents = (home, label) => join(home, "Library", "LaunchAgents", `${label}.plist`);

/** Every file, folder and link under `root`, with its bytes. */
function snapshot(root) {
	const out = {};
	const walk = (dir) => {
		for (const name of readdirSync(dir)) {
			const p = join(dir, name);
			const st = lstatSync(p);
			if (st.isSymbolicLink()) out[p] = `link ${readlinkSync(p)}`;
			else if (st.isDirectory()) {
				out[p] = "folder";
				walk(p);
			} else out[p] = readFileSync(p, "utf8");
		}
	};
	walk(root);
	return out;
}

/** A launchctl that keeps the loaded labels in a set and records each call. */
function fakeLaunchctl(loaded = new Set()) {
	const calls = [];
	const launchctl = (args) => {
		calls.push(args.join(" "));
		const [verb, target] = args;
		const label = verb === "bootstrap" ? basename(args[2], ".plist") : target.split("/").pop();
		if (verb === "print" || verb === "bootout") {
			if (!loaded.has(label)) throw new Error("not loaded");
			if (verb === "bootout") loaded.delete(label);
		} else if (verb === "bootstrap") loaded.add(label);
	};
	return { launchctl, loaded, calls, uid: 501 };
}

/** A home with the old tools' settings and an earlier settings.json of this tool, and a folder of apps. */
function oldWorld() {
	const home = newHome();
	write(join(home, ".virama", "config.json"), { highMark: 85, onHot: ["/opt/made-up/hot.sh"], onCold: ["/opt/made-up/cold.sh", "x"], scriptTimeoutSec: 30, metrics: true });
	write(join(home, ".trash-panda", "settings.json"), { preview: true, lowMarkPct: 15 });
	write(join(home, ".swarmjanitor", "settings.json"), { boards: [{ db: "/opt/b/db.json", worktrees: "/opt/b/wt" }] });
	write(claudeSettingsPath(home), { model: "made-up", hooks: { SessionStart: [{ matcher: "startup", hooks: [{ type: "command", command: OLD_HOOK }] }], Stop: [{ hooks: [OTHER_HOOK] }] } });
	const apps = join(home, "Applications");
	write(join(apps, "Swarm Janitor.app", "Contents", "MacOS", "Swarm Janitor"), "app");
	return { home, apps };
}

const TP_PKG = OLD["trash-panda"].pkg;

test("setup-moves-and-installs: old settings copied, scripts and metrics carried, jobs loaded, hook and auto-update on", async () => {
	const { home, apps } = oldWorld();
	const before = snapshot(home);
	const ctl = fakeLaunchctl();
	const r = await setup({ home, nodePath: NODE, scriptPath: SCRIPT, apps: [apps], ...ctl });
	assert.deepEqual(r.problems, []);
	const dir = join(home, ".swarmjanitor");

	// The old settings, byte for byte, and the old files left where they were.
	assert.equal(readFileSync(keptPath(home, "virama", "config.json"), "utf8"), before[join(home, ".virama", "config.json")]);
	assert.equal(readFileSync(keptPath(home, "trash-panda", "settings.json"), "utf8"), before[join(home, ".trash-panda", "settings.json")]);
	assert.ok(existsSync(join(home, ".virama", "config.json")));
	assert.deepEqual(json(join(dir, "hooks.json")), { onHot: ["/opt/made-up/hot.sh"], onCold: ["/opt/made-up/cold.sh", "x"], scriptTimeoutSec: 30 });
	assert.equal(readFileSync(join(dir, "metrics"), "utf8").trim(), "on");
	assert.deepEqual(json(join(dir, "settings.json")), { boards: [{ db: "/opt/b/db.json", worktrees: "/opt/b/wt" }], autoUpdate: true });

	// The three jobs: written, and loaded.
	assert.equal(readFileSync(agents(home, "io.github.swarmjanitor.engine"), "utf8"), jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir }));
	assert.equal(readFileSync(agents(home, "io.github.swarmjanitor.update"), "utf8"), jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir, update: true }));
	assert.match(readFileSync(agents(home, "io.github.swarmjanitor.app"), "utf8"), /Swarm Janitor\.app/);
	assert.deepEqual([...ctl.loaded].sort(), ["io.github.swarmjanitor.app", "io.github.swarmjanitor.engine", "io.github.swarmjanitor.update"]);

	// The session-end hook beside the hooks already there; nothing else in Claude's settings changes.
	const claude = json(claudeSettingsPath(home));
	assert.deepEqual(claude.hooks.SessionEnd, [{ hooks: [{ type: "command", command: hookCommand(NODE, SCRIPT) }] }]);
	assert.equal(claude.model, "made-up");
	assert.deepEqual(claude.hooks.Stop, [{ hooks: [OTHER_HOOK] }]);
	assert.equal(claude.hooks.SessionStart[0].hooks[0].command, OLD_HOOK);

	// Every file it wrote, and no other.
	const after = snapshot(home);
	const files = Object.keys(after).filter((p) => !(p in before) && after[p] !== "folder").map((p) => p.slice(home.length + 1)).sort();
	assert.deepEqual(files, [
		".swarmjanitor/hooks.json",
		".swarmjanitor/metrics",
		".swarmjanitor/old/trash-panda/settings.json",
		".swarmjanitor/old/virama/config.json",
		"Library/LaunchAgents/io.github.swarmjanitor.app.plist",
		"Library/LaunchAgents/io.github.swarmjanitor.engine.plist",
		"Library/LaunchAgents/io.github.swarmjanitor.update.plist",
	]);

	// A second run changes nothing and loads nothing again.
	ctl.calls.length = 0;
	const again = await setup({ home, nodePath: NODE, scriptPath: SCRIPT, apps: [apps], ...ctl });
	assert.deepEqual(again, { changes: [], problems: [] });
	assert.deepEqual(snapshot(home), after);
	assert.equal(ctl.calls.filter((c) => !c.startsWith("print")).length, 0);
});

test("setup-new-node: a moved node replaces this tool's hook and reloads the jobs; a hooks.json of its own stays", async () => {
	const { home, apps } = oldWorld();
	write(join(home, ".swarmjanitor", "hooks.json"), { onHot: ["/opt/mine.sh"] });
	const ctl = fakeLaunchctl();
	await setup({ home, nodePath: NODE, scriptPath: SCRIPT, apps: [apps], ...ctl });
	const r = await setup({ home, nodePath: "/opt/new/node", scriptPath: SCRIPT, apps: [apps], ...ctl });
	assert.deepEqual(r.changes, ["loaded the job io.github.swarmjanitor.engine", "loaded the job io.github.swarmjanitor.update", "installed the session-end hook in ~/.claude/settings.json"]);
	assert.deepEqual(json(claudeSettingsPath(home)).hooks.SessionEnd, [{ hooks: [{ type: "command", command: hookCommand("/opt/new/node", SCRIPT) }] }]);
	assert.deepEqual(json(join(home, ".swarmjanitor", "hooks.json")), { onHot: ["/opt/mine.sh"] });
});

test("setup-refuses-broken-files: Claude's settings or settings.json that is not JSON is named and left as it is", async () => {
	const home = newHome();
	write(claudeSettingsPath(home), "{ not json");
	write(join(home, ".swarmjanitor", "settings.json"), "[1]");
	const ctl = fakeLaunchctl();
	const r = await setup({ home, nodePath: NODE, scriptPath: SCRIPT, apps: [], ...ctl });
	assert.equal(r.problems.length, 2);
	assert.match(r.problems[0], /auto-update not turned on: .*settings\.json is not a JSON object/);
	assert.match(r.problems[1], /session hook not installed: .*not JSON/);
	assert.equal(readFileSync(claudeSettingsPath(home), "utf8"), "{ not json");
	// The jobs still load; no app, no app job.
	assert.deepEqual([...ctl.loaded].sort(), ["io.github.swarmjanitor.engine", "io.github.swarmjanitor.update"]);
});

/** A home where both old tools are installed and running, with a week of logs. */
function installedWorld() {
	const home = newHome();
	const virama = [{ at: "2026-12-15T10:00:00.000Z", action: "verdict", verdict: "hot", cause: "memory" }, { at: "2026-12-15T10:04:10.000Z", action: "verdict", verdict: "cool", cause: null }];
	write(join(home, ".virama", "log.jsonl"), `${virama.map((l) => JSON.stringify(l)).join("\n")}\n`);
	write(join(home, ".virama", "config.json"), { highMark: 85 });
	write(join(home, ".trash-panda", "removals.jsonl"), `${JSON.stringify({ at: "2026-12-16T00:00:00.000Z", kind: "worktree", bytes: 2 * 1024 ** 3 })}\n`);
	write(join(home, ".trash-panda", "history.jsonl"), `${JSON.stringify({ finishedAt: "2026-12-16T00:00:00.000Z", freeBefore: 50 * 1024 ** 3, freeAfter: 52 * 1024 ** 3 })}\n`);
	write(join(home, ".trash-panda", "history.jsonl.1"), `${JSON.stringify({ finishedAt: "2026-12-14T00:00:00.000Z", freeBefore: 40 * 1024 ** 3, freeAfter: 41 * 1024 ** 3 })}\n`);
	const jobs = ["dev.virama", "io.github.trash-panda.tick", "io.github.trash-panda.app"];
	for (const label of jobs) write(agents(home, label), `<plist>${label}</plist>`);
	write(agents(home, "io.github.swarmjanitor.engine"), "<plist>ours</plist>");
	write(claudeSettingsPath(home), {
		hooks: { SessionStart: [{ matcher: "startup", hooks: [{ type: "command", command: OLD_HOOK }] }, { hooks: [OTHER_HOOK] }], SessionEnd: [{ hooks: [{ type: "command", command: OLD_END_HOOK }] }, { hooks: [{ type: "command", command: hookCommand(NODE, SCRIPT) }] }] },
	});
	const apps = join(home, "Applications");
	for (const app of ["Virama.app", "Trash Panda.app", "Swarm Janitor.app"]) write(join(apps, app, "Contents", "Info.plist"), app);
	mkdirSync(join(home, ".local", "bin"), { recursive: true });
	symlinkSync(join(home, ".virama", "app", "bin", "virama.mjs"), join(home, ".local", "bin", "virama"));
	const packages = new Set(["virama", TP_PKG, "made-up-other"]);
	const npmCalls = [];
	const npm = (args) => {
		npmCalls.push(args.join(" "));
		if (args[0] === "ls") return JSON.stringify({ dependencies: Object.fromEntries([...packages].map((p) => [p, { version: "1.0.0" }])) });
		if (args[0] === "uninstall") packages.delete(args[2]);
		return "";
	};
	const quit = [];
	const ctl = fakeLaunchctl(new Set([...jobs, "io.github.swarmjanitor.engine"]));
	return { home, apps, packages, npm, npmCalls, quit, quitApp: (id) => quit.push(id), ctl };
}

test("retire-removes-old: logs kept first, then the old jobs, hook, apps, packages and link go; a second run changes nothing", async () => {
	const w = installedWorld();
	const before = snapshot(w.home);
	const r = await retire({ home: w.home, apps: [w.apps], npm: w.npm, quitApp: w.quitApp, ...w.ctl });
	assert.deepEqual(r.problems, []);
	assert.equal(r.changes[0], "kept .virama/log.jsonl in old/virama/");

	// The logs, byte for byte, kept in ~/.swarmjanitor/old/<tool>/; the old folders stay.
	for (const [tool, name] of [["virama", "log.jsonl"], ["trash-panda", "removals.jsonl"], ["trash-panda", "history.jsonl"], ["trash-panda", "history.jsonl.1"]]) {
		assert.equal(readFileSync(keptPath(w.home, tool, name), "utf8"), before[join(w.home, `.${tool}`, name)], name);
	}
	assert.ok(existsSync(join(w.home, ".virama", "config.json")));

	// The old jobs unloaded and their files gone; this tool's job untouched.
	assert.deepEqual([...w.ctl.loaded], ["io.github.swarmjanitor.engine"]);
	for (const label of ["dev.virama", "io.github.trash-panda.tick", "io.github.trash-panda.app"]) assert.ok(!existsSync(agents(w.home, label)), label);
	assert.ok(existsSync(agents(w.home, "io.github.swarmjanitor.engine")));

	// Trash Panda's session-start and session-end hooks gone, with their groups; every other hook stays.
	assert.deepEqual(json(claudeSettingsPath(w.home)).hooks, { SessionStart: [{ hooks: [OTHER_HOOK] }], SessionEnd: [{ hooks: [{ type: "command", command: hookCommand(NODE, SCRIPT) }] }] });

	// The old apps quit and deleted; this tool's app stays.
	assert.deepEqual(w.quit, ["io.github.virama.app", "io.github.trash-panda.app"]);
	assert.deepEqual(readdirSync(w.apps), ["Swarm Janitor.app"]);

	// The two old packages uninstalled; another package stays. Virama's link gone.
	assert.deepEqual([...w.packages], ["made-up-other"]);
	assert.ok(!existsSync(join(w.home, ".local", "bin", "virama")) && !lstatSyncSafe(join(w.home, ".local", "bin", "virama")));

	// Every file it removed, and no other.
	const now = snapshot(w.home);
	const removed = Object.keys(before).filter((p) => !(p in now)).map((p) => p.slice(w.home.length + 1)).sort();
	assert.deepEqual(removed, [
		".local/bin/virama",
		"Applications/Trash Panda.app",
		"Applications/Trash Panda.app/Contents",
		"Applications/Trash Panda.app/Contents/Info.plist",
		"Applications/Virama.app",
		"Applications/Virama.app/Contents",
		"Applications/Virama.app/Contents/Info.plist",
		"Library/LaunchAgents/dev.virama.plist",
		"Library/LaunchAgents/io.github.trash-panda.app.plist",
		"Library/LaunchAgents/io.github.trash-panda.tick.plist",
	]);

	// A second run: no change, no uninstall, no quit.
	w.npmCalls.length = 0;
	w.quit.length = 0;
	const again = await retire({ home: w.home, apps: [w.apps], npm: w.npm, quitApp: w.quitApp, ...w.ctl });
	assert.deepEqual(again, { changes: [], problems: [] });
	assert.deepEqual(snapshot(w.home), now);
	assert.deepEqual(w.npmCalls, ["ls -g --depth=0 --json"]);
	assert.deepEqual(w.quit, []);
});

test("retire-local-prefix: old packages installed under ~/.local are uninstalled there, once each", async () => {
	const w = installedWorld();
	// Both old packages live under ~/.local (installed with --prefix ~/.local); npm's own global folder has neither.
	mkdirSync(join(w.home, ".local", "lib", "node_modules"), { recursive: true });
	const local = new Set(["virama", TP_PKG]);
	w.packages.delete("virama");
	w.packages.delete(TP_PKG);
	const calls = [];
	const npm = (args) => {
		calls.push(args.join(" "));
		const at = args.indexOf("--prefix");
		const set = at >= 0 && args[at + 1] === join(w.home, ".local") ? local : w.packages;
		if (args[0] === "ls") return JSON.stringify({ dependencies: Object.fromEntries([...set].map((p) => [p, { version: "1.0.0" }])) });
		if (args[0] === "uninstall") set.delete(args[2]);
		return "";
	};
	const r = await retire({ home: w.home, apps: [w.apps], npm, quitApp: w.quitApp, ...w.ctl });
	assert.deepEqual(r.problems, []);
	assert.deepEqual([...local], []);
	assert.deepEqual([...w.packages], ["made-up-other"]);
	assert.ok(r.changes.includes("uninstalled the package virama from ~/.local"));
	assert.ok(r.changes.includes(`uninstalled the package ${TP_PKG} from ~/.local`));
	calls.length = 0;
	const again = await retire({ home: w.home, apps: [w.apps], npm, quitApp: w.quitApp, ...w.ctl });
	assert.deepEqual(again, { changes: [], problems: [] });
	assert.deepEqual(calls, ["ls -g --depth=0 --json", `ls -g --depth=0 --json --prefix ${join(w.home, ".local")}`]);
});

function lstatSyncSafe(p) {
	try {
		return lstatSync(p);
	} catch {
		return null;
	}
}

test("retire-keeps-before-numbers: after retire, with the old folders gone, report --before reads the kept logs", async () => {
	const w = installedWorld();
	await retire({ home: w.home, apps: [w.apps], npm: w.npm, quitApp: w.quitApp, ...w.ctl });
	rmSync(join(w.home, ".virama"), { recursive: true });
	rmSync(join(w.home, ".trash-panda"), { recursive: true });
	const out = spawnSync(process.execPath, [BIN, "report", "--before", "--to", "2026-12-21T00:00:00Z"], { encoding: "utf8", env: { ...process.env, HOME: w.home } });
	assert.equal(out.status, 0, out.stderr);
	assert.match(out.stdout, /Memory-hot spells: 1, longest 4 min 10 s/);
	assert.match(out.stdout, /Lowest free disk: 40\.0 GB/);
	assert.match(out.stdout, /Space freed: 2\.0 GB/);
	assert.match(out.stdout, /Items removed: 1 \(worktree 1\)/);
});

/** A git whose copy is at `state.head` and whose newest release is at `state.release` (null: none yet); records each call. */
function fakeGit(state, calls = []) {
	return (args) => {
		const cmd = args.slice(2);
		calls.push(`git ${cmd.join(" ")}`);
		if (cmd[0] === "tag") return state.release ? "v0.1.1\nv0.1.0\n" : "";
		if (cmd[0] === "rev-list") return state.held ? "0\n" : "1\n";
		if (cmd[0] === "rev-parse") return `${cmd[1] === "HEAD" ? state.head : cmd[1] === "HEAD:rust" ? (state.tree ?? state.head) : state.release}\n`;
		if (cmd[0] === "merge-base" && state.unmerged) throw new Error("exit 1");
		if (cmd[0] === "checkout") state.head = cmd.at(-1);
		// The files that differ between the code the engine runs and the installed copy: a Node file unless the test names others.
		if (cmd[0] === "diff") return state.diff ?? "src/a.mjs\0";
		return "";
	};
}

const LOOK = ["git rev-parse HEAD", "git fetch -q --no-tags origin +refs/tags/v*:refs/tags/v* +refs/heads/main:refs/remotes/origin/main", "git tag -l v*.*.* --sort=-v:refname", "git rev-parse v0.1.1^{commit}"];

test("update-auto: a release tag on a commit that is not on origin/main leaves the copy in place", () => {
	const dir = newHome();
	const root = newHome();
	mkdirSync(join(root, ".git"));
	write(join(dir, "settings.json"), { autoUpdate: true });
	const calls = [];
	const state = { head: "c1", release: "c2", unmerged: true };
	const r = update({ dir, root, auto: true, git: fakeGit(state, calls), launchctl: () => {}, uid: 501, dry });
	assert.deepEqual(r.changes, []);
	assert.match(r.problems[0], /not on origin\/main/);
	assert.equal(state.head, "c1");
	assert.ok(!calls.some((c) => c.includes("checkout")));
}, );

test("update-log-class: a refused release and a rollback each write one engine log line with a class that starts with update:", () => {
	const classes = (dir) => readFileSync(join(dir, "engine.log"), "utf8").trim().split("\n").map((l) => JSON.parse(l).class);
	const dir = newHome();
	const root = newHome();
	mkdirSync(join(root, ".git"));
	write(join(dir, "settings.json"), { autoUpdate: true });
	update({ dir, root, auto: true, git: fakeGit({ head: "c1", release: "c2", unmerged: true }), launchctl: () => {}, uid: 501, dry });
	assert.deepEqual(classes(dir), ["update:Refused"]);
	// A rollback: c2 loads in the dry start but no engine runs at three runs in a row.
	const dir2 = newHome();
	const root2 = newHome();
	mkdirSync(join(root2, ".git"));
	write(join(dir2, "settings.json"), { autoUpdate: true });
	const state = { head: "c1", release: "c1" };
	const git = fakeGit(state);
	const run = () => update({ dir: dir2, root: root2, auto: true, git, launchctl: () => {}, uid: 501, dry });
	runningOn(dir2, "c1");
	run();
	state.release = "c2";
	rmSync(join(dir2, "engine.pid"));
	run();
	run();
	run();
	assert.deepEqual(classes(dir2), ["update:Rollback"]);
});

test("update-auto: does nothing while auto-update is off; pulls a checkout and restarts the engine when it is on", () => {
	const dir = newHome();
	const root = newHome();
	mkdirSync(join(root, ".git"));
	const calls = [];
	const git = fakeGit({ head: "c1", release: "c2" }, calls);
	const launchctl = (args) => calls.push(`launchctl ${args.join(" ")}`);
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }), { changes: [], problems: [] });
	assert.deepEqual(calls, []);
	write(join(dir, "settings.json"), { autoUpdate: true });
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }).changes, ["updated the installed copy and restarted the engine"]);
	assert.deepEqual(calls, [...LOOK, "git rev-list --count HEAD..c2", "git merge-base --is-ancestor c2 refs/remotes/origin/main", "git checkout -q -B main c2", "launchctl kickstart -k gui/501/io.github.swarmjanitor.engine"]);
	// Already up to date: no checkout, no restart.
	calls.length = 0;
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }), { changes: [], problems: [] });
	assert.deepEqual(calls, LOOK);
	// Not a checkout (the package is private, so nothing is installed from npm): no copy to read is named.
	const r = update({ dir, root: newHome(), launchctl, uid: 501, dry });
	assert.deepEqual(r.changes, []);
	assert.match(r.problems[0], /^update failed: /);
});

/** An installed copy with the Swift package; the fake swift writes the probe unless told to fail. */
function copyWithPackage() {
	const root = newHome();
	write(join(root, "mac", "Package.swift"), "// made-up package");
	const calls = [];
	const swift = (args) => {
		calls.push(args.join(" "));
		if (swift.fail) throw new Error("swift: made-up failure");
		write(join(root, "mac", ".build", "release", "swarmjanitor-probe"), "probe");
	};
	return { root, swift, calls, script: join(root, "bin", "swarmjanitor.mjs") };
}

test("setup-builds-probe: a copy with no probe builds it before the engine job loads; a built probe is not built again", async () => {
	const { home } = oldWorld();
	const c = copyWithPackage();
	const ctl = fakeLaunchctl();
	const r = await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], swift: c.swift, ...ctl });
	assert.deepEqual(r.problems, []);
	assert.ok(r.changes.indexOf("built the probe (mac/.build/release/swarmjanitor-probe)") < r.changes.indexOf("loaded the job io.github.swarmjanitor.engine"));
	assert.deepEqual(c.calls, [`build -c release --product swarmjanitor-probe --package-path ${join(c.root, "mac")}`]);
	const again = await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], swift: c.swift, ...ctl });
	assert.deepEqual(again, { changes: [], problems: [] });
	assert.equal(c.calls.length, 1);
});

test("setup-probe-fails: a failed build is named and the jobs still load", async () => {
	const { home } = oldWorld();
	const c = copyWithPackage();
	c.swift.fail = true;
	const ctl = fakeLaunchctl();
	const r = await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], swift: c.swift, ...ctl });
	assert.deepEqual(r.problems, ["probe not built: swift: made-up failure"]);
	assert.ok(ctl.loaded.has("io.github.swarmjanitor.engine"));
});

test("update-rebuilds-probe: a pulled checkout builds the probe again before the engine restarts", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const c = copyWithPackage();
	mkdirSync(join(c.root, ".git"));
	const order = [];
	const git = fakeGit({ head: "c1", release: "c2" });
	const swift = (args) => {
		order.push("swift");
		c.swift(args);
	};
	const launchctl = () => order.push("restart");
	assert.deepEqual(update({ dir, root: c.root, auto: true, git, swift, launchctl, uid: 501, dry }), { changes: ["updated the installed copy and restarted the engine"], problems: [] });
	assert.deepEqual(order, ["swift", "restart"]);
});

test("update-builds-missing-probe: an up-to-date copy with no probe builds it once, then does nothing", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const c = copyWithPackage();
	mkdirSync(join(c.root, ".git"));
	const git = fakeGit({ head: "c1", release: "c1" });
	const launchctl = () => assert.fail("no restart");
	assert.deepEqual(update({ dir, root: c.root, auto: true, git, swift: c.swift, launchctl, uid: 501, dry }), { changes: ["built the probe"], problems: [] });
	assert.deepEqual(update({ dir, root: c.root, auto: true, git, swift: c.swift, launchctl, uid: 501, dry }), { changes: [], problems: [] });
	assert.equal(c.calls.length, 1);
});

test("update-follows-release: a copy on a commit no release holds (a squash-merged branch) moves to the release", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const root = newHome();
	mkdirSync(join(root, ".git"));
	const state = { head: "branch-commit", release: "squashed" };
	const r = update({ dir, root, auto: true, git: fakeGit(state), launchctl: () => {}, uid: 501, dry });
	assert.deepEqual(r.changes, ["updated the installed copy and restarted the engine"]);
	assert.equal(state.head, "squashed");
});

test("update-only-to-a-release: with no release yet, or a copy that holds the newest one already, nothing moves and nothing restarts", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const root = newHome();
	mkdirSync(join(root, ".git"));
	runningOn(dir, "later-main");
	const launchctl = () => assert.fail("no restart");
	for (const state of [{ head: "later-main", release: null }, { head: "later-main", release: "c1", held: true }]) {
		assert.deepEqual(update({ dir, root, auto: true, git: fakeGit(state), launchctl, uid: 501, dry }), { changes: [], problems: [] });
		assert.equal(state.head, "later-main");
	}
});

/** The engine as a running engine leaves it: its lock (this live test process) and the code it started from. */
function runningOn(dir, code) {
	write(join(dir, "engine.pid"), String(process.pid));
	write(join(dir, "engine.json"), { pid: process.pid, code });
}

test("update-restarts-stale-engine: a copy another program pulled restarts an engine that runs older code, once", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const root = newHome();
	mkdirSync(join(root, ".git"));
	// Another program (a git pull) already moved the copy to c2; the engine still runs c1.
	const git = fakeGit({ head: "c2", release: "c2" });
	const restarts = [];
	const launchctl = (args) => restarts.push(args.join(" "));
	runningOn(dir, "c1");
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }), { changes: ["restarted the engine: it ran c1, the installed copy is c2"], problems: [] });
	assert.deepEqual(restarts, ["kickstart -k gui/501/io.github.swarmjanitor.engine"]);
	// The new engine names c2: nothing more to do.
	runningOn(dir, "c2");
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }), { changes: [], problems: [] });
	assert.equal(restarts.length, 1);
	// An engine from before this record (no engine.json) is restarted; so is one whose record names another process.
	rmSync(join(dir, "engine.json"));
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }).changes, ["restarted the engine: it ran unknown code, the installed copy is c2"]);
	write(join(dir, "engine.json"), { pid: process.pid + 1, code: "c2" });
	assert.equal(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }).changes.length, 1);
	// No engine runs (no live lock): launchd starts the installed code, nothing to restart.
	write(join(dir, "engine.pid"), "999999999");
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }), { changes: [], problems: [] });
	assert.equal(restarts.length, 3);
});

test("update-waits-for-walk: an engine that walks is left alone and a later run restarts it, once; a walk over 15 minutes old holds nothing", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const root = newHome();
	mkdirSync(join(root, ".git"));
	const git = fakeGit({ head: "c2", release: "c2" });
	const restarts = [];
	const launchctl = (args) => restarts.push(args.join(" "));
	const now = Date.now();
	runningOn(dir, "c1");
	write(join(dir, "engine.json"), { pid: process.pid, code: "c1", walkSince: now - 60_000 });
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry, now }).changes, ["the engine walks: a later run restarts it on c2"]);
	assert.deepEqual(restarts, []);
	write(join(dir, "engine.json"), { pid: process.pid, code: "c1", walkSince: now - MARKS.slowEveryMs });
	update({ dir, root, auto: true, git, launchctl, uid: 501, dry, now });
	assert.deepEqual(restarts, ["kickstart -k gui/501/io.github.swarmjanitor.engine"]);
});

test("update-job: the update job runs update --auto, every 5 minutes, not at load, logged to update.log", () => {
	const text = jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir: "/Users/me/.swarmjanitor", update: true });
	assert.match(text, /<string>io\.github\.swarmjanitor\.update<\/string>/);
	assert.match(text, /exec "\$0" "\$1" update --auto<\/string>/);
	assert.match(text, /<key>StartInterval<\/key>\s*<integer>300<\/integer>/);
	assert.doesNotMatch(text, /RunAtLoad|KeepAlive/);
	assert.match(text, /\/Users\/me\/\.swarmjanitor\/update\.log/);
});

test("update-job-refresh: an engine start rewrites an older update job with the node and script it names, once; no job, nothing", async () => {
	const home = newHome();
	const dir = join(home, ".swarmjanitor");
	const calls = [];
	const launchctl = (args) => calls.push(args.slice(0, 1).join(" "));
	assert.deepEqual(await refreshUpdateJob({ home, dir, launchctl, uid: 501 }), { changed: false });
	assert.deepEqual(calls, []);
	const file = join(home, "Library", "LaunchAgents", "io.github.swarmjanitor.update.plist");
	mkdirSync(join(home, "Library", "LaunchAgents"), { recursive: true });
	// The job an older setup wrote: checked once a day.
	writeFileSync(file, jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir, update: true }).replace("<integer>300</integer>", "<integer>86400</integer>"));
	assert.deepEqual(await refreshUpdateJob({ home, dir, launchctl, uid: 501 }), { changed: true });
	assert.equal(readFileSync(file, "utf8"), jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir, update: true }));
	assert.deepEqual(calls, ["bootout", "bootstrap"]);
	calls.length = 0;
	assert.deepEqual(await refreshUpdateJob({ home, dir, launchctl, uid: 501 }), { changed: false });
	assert.deepEqual(calls, []);
});

test("engine-job-priority: the engine runs at standard priority, niced, never as background work; the update job stays background work", () => {
	const engine = jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir: "/Users/me/.swarmjanitor" });
	assert.match(engine, /<key>ProcessType<\/key>\s*<string>Standard<\/string>\s*<key>Nice<\/key>\s*<integer>10<\/integer>/);
	assert.doesNotMatch(engine, /Background/);
	assert.match(jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir: "/Users/me/.swarmjanitor", update: true }), /<key>ProcessType<\/key>\s*<string>Background<\/string>/);
});

test("engine-job-refresh: an update rewrites and reloads an engine job an older setup wrote as background work, once; with --auto only while auto-update is on", async () => {
	const home = newHome();
	const dir = join(home, ".swarmjanitor");
	const calls = [];
	const launchctl = (args) => calls.push(args.slice(0, 1).join(" "));
	assert.deepEqual(await refreshEngineJob({ home, dir, launchctl, uid: 501 }), { changes: [], problems: [] });
	const file = join(home, "Library", "LaunchAgents", "io.github.swarmjanitor.engine.plist");
	mkdirSync(join(home, "Library", "LaunchAgents"), { recursive: true });
	const now = jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir });
	const older = now.replace(/<key>ProcessType<\/key>[\s\S]*?<integer>10<\/integer>/, "<key>ProcessType</key>\n\t<string>Background</string>");
	assert.notEqual(older, now);
	writeFileSync(file, older);
	// Auto-update off: the job stays as it is.
	assert.deepEqual(await refreshEngineJob({ home, dir, auto: true, launchctl, uid: 501 }), { changes: [], problems: [] });
	assert.equal(readFileSync(file, "utf8"), older);
	write(join(dir, "settings.json"), { autoUpdate: true });
	assert.deepEqual(await refreshEngineJob({ home, dir, auto: true, launchctl, uid: 501 }), { changes: ["rewrote the engine job and started the engine again"], problems: [] });
	assert.equal(readFileSync(file, "utf8"), now);
	assert.deepEqual(calls, ["bootout", "bootstrap"]);
	calls.length = 0;
	assert.deepEqual(await refreshEngineJob({ home, dir, auto: true, launchctl, uid: 501 }), { changes: [], problems: [] });
	// The job file is up to date: the run only checks that its job is loaded.
	assert.deepEqual(calls, ["print"]);
});

test("engine-job-reload: the update run loads the engine job again when its file exists and the job is not loaded, and says so", async () => {
	const home = newHome();
	const dir = join(home, ".swarmjanitor");
	write(join(dir, "settings.json"), { autoUpdate: true });
	const l = fakeLaunchctl();
	// No job file: nothing to load.
	assert.deepEqual(await refreshEngineJob({ home, dir, auto: true, ...l }), { changes: [], problems: [] });
	const file = join(home, "Library", "LaunchAgents", "io.github.swarmjanitor.engine.plist");
	mkdirSync(join(home, "Library", "LaunchAgents"), { recursive: true });
	const text = jobPlist({ nodePath: NODE, scriptPath: SCRIPT, dir });
	writeFileSync(file, text);
	assert.deepEqual(await refreshEngineJob({ home, dir, auto: true, ...l }), { changes: ["loaded the engine job again: it was not loaded"], problems: [] });
	assert.ok(l.loaded.has("io.github.swarmjanitor.engine"));
	assert.equal(readFileSync(file, "utf8"), text);
	// Loaded now: a second run changes nothing.
	assert.deepEqual(await refreshEngineJob({ home, dir, auto: true, ...l }), { changes: [], problems: [] });
	// Auto-update off: the job is left as it is.
	l.loaded.clear();
	write(join(dir, "settings.json"), { autoUpdate: false });
	assert.deepEqual(await refreshEngineJob({ home, dir, auto: true, ...l }), { changes: [], problems: [] });
	assert.equal(l.loaded.size, 0);
});

test("update-dry-start-refuses: a new release whose engine does not load is not installed, the old copy keeps running, and the fault is reported once", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const root = newHome();
	mkdirSync(join(root, ".git"));
	const calls = [];
	const state = { head: "c1", release: "c2" };
	const git = fakeGit(state, calls);
	const dried = [];
	const bad = (_root, commit) => (dried.push(commit), "SyntaxError: made-up import");
	const launchctl = () => assert.fail("no restart");
	runningOn(dir, "c1");
	const first = update({ dir, root, auto: true, git, launchctl, uid: 501, dry: bad });
	assert.deepEqual(first.changes, []);
	assert.equal(first.problems.length, 1);
	assert.match(first.problems[0], /^not installed c2: its engine does not load \(SyntaxError: made-up import\)/);
	assert.equal(state.head, "c1");
	assert.ok(!calls.some((c) => c.startsWith("git checkout")));
	// The same commit is not tried again and not reported again.
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry: bad }), { changes: [], problems: [] });
	assert.deepEqual(dried, ["c2"]);
	// A later release is tried, and installs once it loads.
	state.release = "c3";
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl: () => {}, uid: 501, dry }).changes, ["updated the installed copy and restarted the engine"]);
	assert.equal(state.head, "c3");
});

test("update-rolls-back: an engine that is down at three runs in a row sends the copy back to the last good commit, which is not taken again", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const root = newHome();
	mkdirSync(join(root, ".git"));
	const state = { head: "c1", release: "c1" };
	const git = fakeGit(state);
	const restarts = [];
	const launchctl = (args) => restarts.push(args.join(" "));
	// c1 runs: it becomes the last good commit.
	runningOn(dir, "c1");
	update({ dir, root, auto: true, git, launchctl, uid: 501, dry });
	// The release moves to c2, which loads in the dry start but fails at every real start: no engine runs.
	state.release = "c2";
	rmSync(join(dir, "engine.pid"));
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }).changes, ["updated the installed copy and restarted the engine"]);
	assert.equal(state.head, "c2");
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }), { changes: [], problems: [] });
	assert.equal(state.head, "c2");
	restarts.length = 0;
	const r = update({ dir, root, auto: true, git, launchctl, uid: 501, dry });
	assert.deepEqual(r.changes, ["went back to c1"]);
	assert.match(r.problems[0], /failed to start 3 times in a row; went back to c1/);
	assert.equal(state.head, "c1");
	assert.deepEqual(restarts, ["kickstart -k gui/501/io.github.swarmjanitor.engine"]);
	// The bad commit stays refused, silently; the engine runs c1 again.
	runningOn(dir, "c1");
	assert.deepEqual(update({ dir, root, auto: true, git, launchctl, uid: 501, dry }), { changes: [], problems: [] });
	assert.equal(state.head, "c1");
	assert.equal(restarts.length, 1);
});

test("update-dry-start-real: the load-check command of a real copy loads the engine and exits 0", () => {
	const r = spawnSync(process.execPath, [BIN, "load-check"], { encoding: "utf8" });
	assert.equal(r.status, 0, r.stderr);
	assert.match(r.stdout, /loaded/);
});

/** An installed git copy with a Rust crate; the fake cargo writes the binary unless told to fail or to be missing. */
function copyWithRust(tree = { id: "t1" }) {
	const root = newHome();
	mkdirSync(join(root, ".git"));
	write(join(root, "rust", "Cargo.toml"), "# made-up crate");
	const binary = join(root, "rust", "target", "release", "swarmjanitor-rs");
	const builds = [];
	const cargo = ({ cwd }) => {
		builds.push(cwd);
		if (cargo.missing) throw Object.assign(new Error("cargo not found"), { code: "ENOCARGO" });
		if (cargo.fail) throw new Error("error: made-up compile failure\nmore");
		write(binary, `binary of ${tree.id}`);
	};
	const git = (args) => (args[2] === "rev-parse" && args[3] === "HEAD:rust" ? args.slice(3).map((r) => (r === "HEAD:rust" ? tree.id : r === "HEAD:src/facts.json" ? (tree.facts ?? "f1") : (tree.makers ?? "m1"))).join("\n") + "\n" : args[2] === "tag" ? "v0.1.0\n" : args[2] === "rev-list" ? "1\n" : args[2] === "rev-parse" ? "c1\n" : "");
	// The fake security and codesign: no identity unless `held`; codesign marks the file it is given, or throws `fault`.
	const signed = [];
	const signing = (file, args) => {
		if (file === "/usr/bin/security") return signing.held ? '  1) 0A1B "Swarm Janitor local signing" (CSSMERR_TP_NOT_TRUSTED)\n' : "  0 identities found\n";
		signed.push([file, ...args]);
		const target = args.at(-1);
		write(target, "half signed");
		if (signing.fault) throw signing.fault;
		write(target, `signed binary of ${tree.id}`);
		return "";
	};
	return { root, cargo, builds, binary, git, tree, signing, signed, script: join(root, "bin", "swarmjanitor.mjs") };
}

test("rust-rebuilds-with-its-data: a change of only src/facts.json, or only src/makers.json, builds the Rust engine again", () => {
	for (const key of ["facts", "makers"]) {
		const { home } = oldWorld();
		const c = copyWithRust();
		const dir = join(home, ".swarmjanitor");
		write(join(dir, "settings.json"), { autoUpdate: true });
		const up = () => update({ dir, root: c.root, auto: true, git: c.git, cargo: c.cargo, signing: c.signing, launchctl: () => {}, uid: 501, dry, swift: () => {} });
		up();
		assert.equal(c.builds.length, 1);
		assert.deepEqual(up(), { changes: [], problems: [] });
		c.tree[key] = "changed";
		assert.deepEqual(up().changes, ["built the Rust engine"], key);
		assert.equal(c.builds.length, 2, key);
	}
});

test("rust-build-command: low priority, locked dependencies, release", () => {
	const c = rustBuildCommand("/opt/made-up/cargo");
	assert.deepEqual(c, { file: "/usr/bin/nice", args: ["-n", "19", "/opt/made-up/cargo", "build", "--release", "--locked", "--bin", "swarmjanitor-rs", "--bin", "checks", "--bin", "errtickets"] });
});

test("rust-built-only-when-rust-changed: setup and update build once, again only when the rust tree differs", async () => {
	const { home } = oldWorld();
	const c = copyWithRust();
	const ctl = fakeLaunchctl();
	const r = await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], git: c.git, cargo: c.cargo, signing: c.signing, ...ctl });
	assert.deepEqual(r.problems, []);
	assert.ok(r.changes.includes("built the Rust engine (rust/target/release/swarmjanitor-rs)"));
	assert.equal(c.builds.length, 1);
	const dir = join(home, ".swarmjanitor");
	write(join(dir, "settings.json"), { autoUpdate: true });
	const launch = [];
	const up = () => update({ dir, root: c.root, auto: true, git: c.git, cargo: c.cargo, signing: c.signing, launchctl: (a) => launch.push(a.join(" ")), uid: 501, dry, swift: () => {} });
	assert.deepEqual(up(), { changes: [], problems: [] });
	assert.equal(c.builds.length, 1);
	c.tree.id = "t2";
	assert.deepEqual(up().changes, ["built the Rust engine"]);
	assert.equal(c.builds.length, 2);
	assert.equal(readFileSync(c.binary, "utf8"), "binary of t2");
	assert.deepEqual(launch, ["kickstart -k gui/501/io.github.swarmjanitor.rust"]);
	assert.deepEqual(up(), { changes: [], problems: [] });
	assert.equal(c.builds.length, 2);
});

function rustWalkWorld() {
	const { home } = oldWorld();
	const c = copyWithRust();
	const dir = join(home, ".swarmjanitor");
	write(join(dir, "settings.json"), { autoUpdate: true });
	const launch = [];
	const state = { now: Date.now() };
	const up = () => update({ dir, root: c.root, auto: true, git: c.git, cargo: c.cargo, signing: c.signing, launchctl: (a) => launch.push(a.join(" ")), uid: 501, dry, swift: () => {}, now: state.now });
	up();
	launch.length = 0;
	return { c, dir, launch, state, up };
}
const RUST_JOB = "kickstart -k gui/501/io.github.swarmjanitor.rust";

test("rust-walk-guard: a new Rust binary does not restart an engine that records a walk under the limit, and a later run restarts it", () => {
	const { c, dir, launch, state, up } = rustWalkWorld();
	write(join(dir, "rust-walk.json"), { pid: process.pid, walkSince: state.now - 20 * 60_000 });
	c.tree.id = "t2";
	assert.deepEqual(up().changes, ["built the Rust engine"]);
	assert.equal(c.builds.length, 2);
	assert.deepEqual(launch, [], "a walking Rust engine is left running");
	assert.ok(existsSync(join(dir, "rust-restart.json")), "the restart is marked as due");
	assert.deepEqual(up().changes, [], "no new build, and still walking");
	assert.deepEqual(launch, []);
	assert.equal(RUST_WALK_LIMIT_MS > 24 * 60_000, true);
});

test("rust-walk-ends: after the walk ends, or past the limit, one later run restarts the Rust engine once", () => {
	for (const ending of ["ended", "limit", "dead"]) {
		const { c, dir, launch, state, up } = rustWalkWorld();
		write(join(dir, "rust-walk.json"), { pid: process.pid, walkSince: state.now - 5 * 60_000 });
		c.tree.id = "t2";
		up();
		assert.deepEqual(launch, [], ending);
		if (ending === "ended") write(join(dir, "rust-walk.json"), { pid: process.pid });
		if (ending === "limit") state.now += RUST_WALK_LIMIT_MS;
		if (ending === "dead") write(join(dir, "rust-walk.json"), { pid: 999999999, walkSince: state.now });
		up();
		assert.deepEqual(launch, [RUST_JOB], ending);
		assert.ok(!existsSync(join(dir, "rust-restart.json")), ending);
		up();
		assert.deepEqual(launch, [RUST_JOB], `${ending}: once`);
	}
});

test("rust-signed: with the identity each build is signed under one identifier, before the job restarts, and is not rebuilt for it", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const c = copyWithRust();
	c.signing.held = true;
	const events = [];
	const signing = (file, args) => {
		if (file === "/usr/bin/codesign") events.push("sign");
		return c.signing(file, args);
	};
	const launchctl = (a) => events.push(a.join(" "));
	const up = () => update({ dir, root: c.root, auto: true, git: c.git, cargo: c.cargo, signing, launchctl, uid: 501, dry, swift: () => {} });
	const r = up();
	assert.deepEqual(r.problems, []);
	assert.deepEqual(events, ["sign", "kickstart -k gui/501/io.github.swarmjanitor.rust"]);
	assert.deepEqual(c.signed, [["/usr/bin/codesign", "--force", "--sign", "Swarm Janitor local signing", "--identifier", "io.github.swarmjanitor.rust", `${c.binary}.signing`]]);
	assert.equal(readFileSync(c.binary, "utf8"), "signed binary of t1");
	assert.ok(!existsSync(`${c.binary}.signing`));
	assert.deepEqual(up(), { changes: [], problems: [] });
	assert.equal(c.builds.length, 1);
	assert.equal(c.signed.length, 1);
});

test("rust-unsigned: with no identity the built binary is left as it is, and nothing is reported", async () => {
	const { home } = oldWorld();
	const c = copyWithRust();
	const r = await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], git: c.git, cargo: c.cargo, signing: c.signing, ...fakeLaunchctl() });
	assert.deepEqual(r.problems, []);
	assert.deepEqual(c.signed, []);
	assert.equal(readFileSync(c.binary, "utf8"), "binary of t1");
});

test("rust-signing-fails: a failure or a timeout is one problem line, the built binary stays whole and the engine setting is kept", async () => {
	for (const [fault, why] of [
		[new Error("made-up keychain refusal\nmore"), "made-up keychain refusal"],
		[Object.assign(new Error("spawnSync /usr/bin/codesign ETIMEDOUT"), { code: "ETIMEDOUT" }), "timed out"],
	]) {
		const line = `rust engine built but signing failed (${why}): a folder permission box may appear`;
		const { home } = oldWorld();
		const c = copyWithRust();
		c.signing.held = true;
		c.signing.fault = fault;
		const ctl = fakeLaunchctl();
		const r = await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], git: c.git, cargo: c.cargo, signing: c.signing, ...ctl });
		assert.deepEqual(r.problems, [line]);
		assert.ok(ctl.loaded.has("io.github.swarmjanitor.rust"));
		assert.equal(readFileSync(c.binary, "utf8"), "binary of t1");
		assert.ok(!existsSync(`${c.binary}.signing`));
		const dir = join(home, ".swarmjanitor");
		assert.notEqual(json(join(dir, "settings.json")).engine, "node");
		c.tree.id = "t2";
		const launch = [];
		const up = update({ dir, root: c.root, auto: true, git: c.git, cargo: c.cargo, signing: c.signing, launchctl: (a) => launch.push(a.join(" ")), uid: 501, dry, swift: () => {} });
		assert.deepEqual(up.problems, [line]);
		assert.deepEqual(launch, ["kickstart -k gui/501/io.github.swarmjanitor.rust"]);
		assert.equal(readFileSync(c.binary, "utf8"), "binary of t2");
	}
});

test("rust-no-cargo: the Node engine goes on, the status says why, a second run does not ask again", async () => {
	const { home } = oldWorld();
	const c = copyWithRust();
	c.cargo.missing = true;
	const ctl = fakeLaunchctl();
	const r = await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], git: c.git, cargo: c.cargo, signing: c.signing, ...ctl });
	assert.deepEqual(r.problems, ["rust engine not built: cargo not found: the Node engine goes on"]);
	assert.ok(ctl.loaded.has("io.github.swarmjanitor.engine"));
	assert.ok(!ctl.loaded.has("io.github.swarmjanitor.rust"));
	const st = json(join(home, ".swarmjanitor", "rust.json"));
	assert.equal(st.state, "no-cargo");
	assert.match(st.why, /cargo not found/);
	const dir = join(home, ".swarmjanitor");
	// With no cargo setup names the Node engine once, so a Mac always has an engine that cleans.
	assert.equal(json(join(dir, "settings.json")).engine, "node");
	assert.equal(r.changes.filter((c) => c.startsWith("set the engine to node")).length, 1);
	write(join(dir, "settings.json"), { autoUpdate: true });
	const launch = [];
	const moved = update({ dir, root: c.root, auto: true, git: (a) => (a[3] === "v0.1.0^{commit}" ? "c2\n" : c.git(a)), cargo: c.cargo, signing: c.signing, launchctl: (a) => launch.push(a.join(" ")), uid: 501, dry, swift: () => {} });
	assert.deepEqual(moved.changes, ["updated the installed copy and restarted the engine"]);
	assert.deepEqual(launch, ["kickstart -k gui/501/io.github.swarmjanitor.engine"]);
	assert.equal(c.builds.length, 1);
});

test("rust-build-fails: the last good binary stays, the status says why, the Rust job is not restarted", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const c = copyWithRust();
	const launch = [];
	const run = () => update({ dir, root: c.root, auto: true, git: (a) => (a[3] === "v0.1.0^{commit}" ? `c${launch.length + 2}\n` : c.git(a)), cargo: c.cargo, signing: c.signing, launchctl: (a) => launch.push(a.join(" ")), uid: 501, dry, swift: () => {} });
	run();
	assert.equal(readFileSync(c.binary, "utf8"), "binary of t1");
	const before = launch.length;
	c.tree.id = "t2";
	c.cargo.fail = true;
	const r = run();
	assert.deepEqual(r.problems, ["rust engine not built: the build failed: error: made-up compile failure; the last good binary stays"]);
	assert.equal(readFileSync(c.binary, "utf8"), "binary of t1");
	assert.equal(json(join(dir, "rust.json")).state, "failed");
	assert.ok(!launch.slice(before).some((l) => l.endsWith(".rust")));
});

test("rust-own-job: its own label, log and lock; a failed load of it never stops the Node engine's job", async () => {
	const text = rustJobPlist({ binary: "/opt/made-up/rust/target/release/swarmjanitor-rs", dir: "/Users/me/.swarmjanitor" });
	assert.match(text, /<string>io\.github\.swarmjanitor\.rust<\/string>/);
	assert.match(text, /<string>\/opt\/made-up\/rust\/target\/release\/swarmjanitor-rs<\/string>\s*<string>--dir<\/string>\s*<string>\/Users\/me\/\.swarmjanitor<\/string>/);
	assert.match(text, /<string>--roots-from-cache<\/string>\s*<string>yes<\/string>/, "the preview walks the roots Node keeps, so its verdicts meet Node's");
	assert.match(text, /<string>--own-cache<\/string>\s*<string>yes<\/string>/, "the walk owns the cache, so it removes what the judge lets go while the setting names rust");
	assert.match(text, /\/Users\/me\/\.swarmjanitor\/rust\.log/);
	const withFacts = rustJobPlist({ binary: "/opt/made-up/swarmjanitor-rs", dir: "/Users/me/.swarmjanitor", facts: "/opt/made-up/src/facts.json" });
	assert.match(withFacts, /<string>--facts<\/string>\s*<string>\/opt\/made-up\/src\/facts\.json<\/string>/, "the process look reads the protected list, so it can end finished programs");
	assert.match(text, /<key>KeepAlive<\/key>/);
	assert.doesNotMatch(text, /engine\.log|engine\.pid|swarmjanitor\.engine/);
	// The lock is a file of its own in the binary itself.
	assert.match(readFileSync(new URL("../rust/src/consts.rs", import.meta.url), "utf8"), /LOCK_FILE: &str = "rust\.lock"/);
	const { home } = oldWorld();
	const c = copyWithRust();
	const ctl = fakeLaunchctl();
	const bad = (args) => {
		if (args[0] === "bootstrap" && args[2].includes(".rust.")) throw new Error("made-up load failure");
		return ctl.launchctl(args);
	};
	const r = await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], git: c.git, cargo: c.cargo, signing: c.signing, launchctl: bad, uid: 501 });
	assert.deepEqual(r.problems, ["io.github.swarmjanitor.rust: launchctl bootstrap failed: made-up load failure"]);
	assert.ok(ctl.loaded.has("io.github.swarmjanitor.engine"));
	assert.ok(!existsSync(agents(home, "io.github.swarmjanitor.rust")));
	// With the binary and a working launchctl, it loads on its own, once.
	const ok = fakeLaunchctl();
	const again = await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], git: c.git, cargo: c.cargo, signing: c.signing, ...ok });
	assert.ok(again.changes.includes("loaded the job io.github.swarmjanitor.rust"));
	assert.equal((await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], git: c.git, cargo: c.cargo, signing: c.signing, ...ok })).changes.length, 0);
});

test("update-auto: each problem line goes to platform.notify once, and a failing notify stops nothing", async () => {
	const sent = [];
	await notifyProblems(["update failed: a", "rolled back: b"], async (n) => {
		sent.push(n);
		throw new Error("no notifier");
	});
	assert.deepEqual(sent, [
		{ title: "Swarm Janitor", body: "update failed: a" },
		{ title: "Swarm Janitor", body: "rolled back: b" },
	]);
	await notifyProblems([], () => assert.fail("no problem, no notice"));
});

test("update-restarts-only-the-engine-that-changed: a release of rust/ alone leaves the Node engine running; a release of Node files alone builds no Rust", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const root = newHome();
	mkdirSync(join(root, ".git"));
	write(join(root, "rust", "Cargo.toml"), "# made-up crate");
	const restarts = [];
	const launchctl = (args) => restarts.push(args.join(" "));
	let builds = 0;
	const cargo = () => {
		builds++;
		write(join(root, "rust", "target", "release", "swarmjanitor-rs"), "binary");
	};
	const signing = () => "  0 identities found\n";
	const NODE_JOB = "kickstart -k gui/501/io.github.swarmjanitor.engine";
	const RUST_JOB = "kickstart -k gui/501/io.github.swarmjanitor.rust";
	// Rust files only: the Rust engine is built and restarted, the Node engine is not.
	const rustOnly = { head: "c1", release: "c2", diff: "rust/src/walk.rs\0README.md\0", tree: "rust-tree-1" };
	runningOn(dir, "c1");
	const r = update({ dir, root, auto: true, git: fakeGit(rustOnly), cargo, signing, launchctl, uid: 501, dry });
	assert.deepEqual(r.problems, []);
	assert.equal(builds, 1);
	assert.equal(restarts.filter((x) => x === NODE_JOB).length, 0);
	assert.equal(restarts.filter((x) => x === RUST_JOB).length, 1);
	// Node files only: the Node engine restarts once and the Rust engine is not built or restarted again.
	restarts.length = 0;
	runningOn(dir, "c2");
	const nodeOnly = { head: "c2", release: "c3", diff: "src/setup.mjs\0", tree: "rust-tree-1" };
	const git = fakeGit(nodeOnly);
	const r2 = update({ dir, root, auto: true, git, cargo, signing, launchctl, uid: 501, dry });
	assert.deepEqual(r2.problems, []);
	assert.equal(builds, 1);
	assert.deepEqual(restarts, [NODE_JOB]);
});

test("update-rust-only-then-node: the engine keeps its recorded code, so a later Node change restarts it, and a walk still holds the restart", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const root = newHome();
	mkdirSync(join(root, ".git"));
	const restarts = [];
	const launchctl = (args) => restarts.push(args.join(" "));
	runningOn(dir, "c1");
	// A words-only release: nothing restarts, and the record of the copy that works moves on.
	const words = { head: "c1", release: "c2", diff: "README.md\0" };
	assert.equal(update({ dir, root, auto: true, git: fakeGit(words), launchctl, uid: 501, dry }).changes.length, 1);
	assert.deepEqual(restarts, []);
	// The next release changes Node files: the diff is read between the engine's own code (c1) and the new release (c3), and the walk holds the restart.
	write(join(dir, "engine.json"), { pid: process.pid, code: "c1", walkSince: Date.now() });
	const nodeFiles = { head: "c2", release: "c3", diff: "bin/swarmjanitor.mjs\0" };
	assert.match(update({ dir, root, auto: true, git: fakeGit(nodeFiles), launchctl, uid: 501, dry }).changes[0], /the engine walks/);
	assert.deepEqual(restarts, []);
	write(join(dir, "engine.json"), { pid: process.pid, code: "c1" });
	assert.equal(update({ dir, root, auto: true, git: fakeGit({ head: "c3", release: "c3", diff: "bin/swarmjanitor.mjs\0" }), launchctl, uid: 501, dry }).changes.length, 1);
	assert.equal(restarts.length, 1);
});

test("setup-writes-claude-settings-by-rename: the hook is written to a temp file renamed over the settings, through a link, leaving no temp file", async () => {
	const home = newHome();
	const real = join(home, "dotfiles", "claude-settings.json");
	write(real, { model: "made-up" });
	const link = claudeSettingsPath(home);
	mkdirSync(join(link, ".."), { recursive: true });
	symlinkSync(real, link);
	const before = statSync(real).ino;
	const r = await setup({ home, nodePath: NODE, scriptPath: SCRIPT, apps: [], ...fakeLaunchctl() });
	assert.deepEqual(r.problems, []);
	assert.ok(lstatSync(link).isSymbolicLink());
	assert.notEqual(statSync(real).ino, before);
	assert.ok(json(real).hooks);
	assert.deepEqual(readdirSync(join(real, "..")), ["claude-settings.json"]);
});

test("update-no-rust-binary: an update with no cargo and no binary sets the Node engine once; a last good binary keeps the setting", () => {
	const dir = newHome();
	write(join(dir, "settings.json"), { autoUpdate: true });
	const c = copyWithRust();
	c.cargo.missing = true;
	const run = () => update({ dir, root: c.root, auto: true, git: c.git, cargo: c.cargo, signing: c.signing, launchctl: () => {}, uid: 501, dry, swift: () => {} });
	const r = run();
	assert.equal(json(join(dir, "settings.json")).engine, "node");
	assert.equal(json(join(dir, "settings.json")).autoUpdate, true);
	assert.equal(r.changes.filter((x) => x.startsWith("set the engine to node")).length, 1);
	assert.equal(run().changes.filter((x) => x.startsWith("set the engine to node")).length, 0);

	const dir2 = newHome();
	write(join(dir2, "settings.json"), { autoUpdate: true });
	const d = copyWithRust();
	const up = () => update({ dir: dir2, root: d.root, auto: true, git: d.git, cargo: d.cargo, signing: d.signing, launchctl: () => {}, uid: 501, dry, swift: () => {} });
	up();
	d.tree.id = "t2";
	d.cargo.fail = true;
	const r2 = up();
	assert.ok(r2.problems.some((p) => p.startsWith("rust engine not built")));
	assert.equal(json(join(dir2, "settings.json")).engine, undefined);
});

const noSigning = () => "";

/** A copy of the code with a crate, the programs it names and a git that moves HEAD and the program list at a checkout. */
function programsWorld(bins) {
	const root = newHome();
	mkdirSync(join(root, ".git"));
	write(join(root, "rust", "Cargo.toml"), "# made-up crate");
	write(join(root, "rust", "programs.json"), { bins });
	const built = [];
	const cargo = ({ bins: wanted }) => {
		built.push(wanted);
		for (const b of wanted) write(join(root, "rust", "target", "release", b), `binary ${b}`);
	};
	const state = { head: "c1", release: "c2", diff: "rust/programs.json\0", tree: "t1" };
	const base = fakeGit(state);
	const git = (args) => base(args);
	return { root, cargo, built, state, git, binary: (b) => join(root, "rust", "target", "release", b) };
}

test("update-new-program: an update from a version that lacks a program to one that needs it builds the program and loads its job in that update, from the new files", async () => {
	const home = newHome();
	const dir = join(home, ".swarmjanitor");
	write(join(dir, "settings.json"), { autoUpdate: true });
	const w = programsWorld(["swarmjanitor-rs"]);
	w.cargo({ bins: ["swarmjanitor-rs"] });
	w.built.length = 0;
	runningOn(dir, "c1");
	const ctl = fakeLaunchctl();
	const order = [];
	// The checkout brings the new list of programs, as it does on a Mac.
	const git = (args) => {
		if (args[2] === "checkout") {
			order.push("checkout");
			write(join(w.root, "rust", "programs.json"), { bins: ["swarmjanitor-rs", "checks"] });
			w.state.tree = "t2";
		}
		return w.git(args);
	};
	let running;
	const fresh = ({ root }) => {
		// The stand-in for the new process: it reads the files that are on disk now.
		order.push("fresh");
		running = ensurePrograms({ home, dir, root, auto: true, git, cargo: w.cargo, signing: noSigning, launchctl: ctl.launchctl, uid: 501 });
		return { changes: [], problems: [] };
	};
	assert.equal(existsSync(w.binary("checks")), false);
	const r = update({ dir, root: w.root, auto: true, git, cargo: w.cargo, signing: noSigning, launchctl: ctl.launchctl, uid: 501, dry, swift: () => {}, fresh });
	assert.deepEqual(order, ["checkout", "fresh"]);
	assert.deepEqual(w.built, [["swarmjanitor-rs", "checks"]]);
	assert.equal(existsSync(w.binary("checks")), true);
	assert.deepEqual(r.problems, []);
	const done = await running;
	assert.deepEqual(done.problems, []);
	assert.ok(ctl.loaded.has("io.github.swarmjanitor.rust"), "the job of the program is loaded");
	// A second look finds nothing missing and builds nothing.
	assert.deepEqual((await ensurePrograms({ home, dir, root: w.root, auto: true, git, cargo: w.cargo, signing: noSigning, launchctl: ctl.launchctl, uid: 501 })).changes, []);
	assert.equal(w.built.length, 1);
});

test("ensure-programs-hourly: a program that was removed is built again at the next look, with one log line that names it", async () => {
	const home = newHome();
	const dir = join(home, ".swarmjanitor");
	write(join(dir, "settings.json"), { autoUpdate: true });
	const w = programsWorld(["swarmjanitor-rs", "checks", "errtickets"]);
	const ctl = fakeLaunchctl();
	const logs = [];
	const look = () => ensurePrograms({ home, dir, root: w.root, git: w.git, cargo: w.cargo, signing: noSigning, launchctl: ctl.launchctl, uid: 501, log: (l) => logs.push(l) });
	await look();
	assert.equal(w.built.length, 1);
	for (const b of ["swarmjanitor-rs", "checks", "errtickets"]) assert.equal(existsSync(w.binary(b)), true);
	logs.length = 0;
	assert.deepEqual((await look()).changes, []);
	assert.equal(w.built.length, 1);
	rmSync(w.binary("checks"));
	const r = await look();
	assert.equal(w.built.length, 2);
	assert.equal(existsSync(w.binary("checks")), true);
	assert.deepEqual(logs, [{ program: "checks", built: true }]);
	assert.deepEqual(r.changes, ["built the program checks"]);
});

test("ensure-programs-failed-build: a build that fails is not tried again every hour for the same files", async () => {
	const home = newHome();
	const dir = join(home, ".swarmjanitor");
	write(join(dir, "settings.json"), { autoUpdate: true });
	const w = programsWorld(["swarmjanitor-rs", "checks"]);
	let tries = 0;
	const cargo = () => {
		tries++;
		throw new Error("made-up compile failure");
	};
	const look = () => ensurePrograms({ home, dir, root: w.root, git: w.git, cargo, signing: noSigning, launchctl: fakeLaunchctl().launchctl, uid: 501 });
	assert.match((await look()).problems[0], /made-up compile failure/);
	assert.deepEqual((await look()).problems, []);
	assert.equal(tries, 1);
});

/** A launchctl whose `print` of the Rust job says it is not running until it is loaded again (bootout, then bootstrap). */
function stuckLaunchctl({ healsOnReload }) {
	const ctl = fakeLaunchctl();
	let reloaded = false;
	let armed = false;
	const launchctl = (args) => {
		const out = ctl.launchctl(args);
		if (args[0] === "bootstrap" && armed && basename(args[2], ".plist") === "io.github.swarmjanitor.rust") reloaded = true;
		if (args[0] === "print" && args[1].endsWith("io.github.swarmjanitor.rust")) return healsOnReload && reloaded ? "state = running\n\tpid = 42\n" : "state = not running\n\tlast exit code = 78: EX_CONFIG\n";
		return out;
	};
	return { ...ctl, launchctl, arm: () => (armed = true) };
}

test("rust-job-not-running: a job launchd cannot start is loaded again; when it still does not run, a problem says so", async () => {
	for (const healsOnReload of [true, false]) {
		const { home } = oldWorld();
		const c = copyWithRust();
		const ctl = stuckLaunchctl({ healsOnReload });
		const wait = async () => {};
		await setup({ home, nodePath: NODE, scriptPath: c.script, apps: [], git: c.git, cargo: c.cargo, signing: c.signing, ...ctl, wait });
		const before = ctl.calls.length;
		ctl.arm();
		const r = await ensureRustJob({ home, root: c.root, checkRunning: true, launchctl: ctl.launchctl, uid: 501, wait });
		const after = ctl.calls.slice(before);
		console.log(after, r, ctl.calls.slice(0,before).filter(c=>c.includes("rust")));
		assert.ok(after.some((x) => x === "bootout gui/501/io.github.swarmjanitor.rust"), "its job is stopped");
		assert.ok(after.some((x) => x.startsWith("bootstrap gui/501")), "and loaded again");
		if (healsOnReload) {
			assert.deepEqual(r.problems, []);
			assert.deepEqual(r.changes, ["loaded the job io.github.swarmjanitor.rust again: it was not running"]);
		} else {
			assert.equal(r.problems.length, 1);
			assert.match(r.problems[0], /does not run, even after its job was loaded again/);
		}
	}
});

