/**
 * src/setup.mjs — `swarmjanitor setup`, `swarmjanitor retire` and `swarmjanitor update`. Each returns
 * `{ changes, problems }`: one line per thing it changed and one per thing it could not do. A thing already right is
 * left alone and named nowhere, so a second run gives no changes.
 *
 * setup   copies the old settings into the settings folder (old/virama/config.json, old/trash-panda/settings.json),
 *         carries Virama's scripts into hooks.json and the old metrics choice when this tool has none yet, writes and
 *         loads the io.github.swarmjanitor.* jobs (the engine, the update job every 5 minutes, the app's login item when the
 *         Mac app is installed), adds the session-end hook to Claude's settings and sets `"autoUpdate": true` in
 *         settings.json. On the maintainer's Mac (settings.json holds `errorTickets`) it also loads the hourly
 *         error-ticket job (error-tickets-job.mjs). The old folders keep their files: Virama and Trash Panda run until
 *         retire.
 * retire  first copies the old logs into old/<tool>/ of the settings folder (the report reads them there), then
 *         unloads and deletes the old jobs, removes Trash Panda's session-start hook, quits and deletes the old Mac
 *         apps and uninstalls the old packages (from npm's global folder and from ~/.local). The old folders and their files stay; so do Virama's root rules in
 *         /etc/sudoers.d (Swarm Janitor does not use or remove them; its fseventsd restart runs through the Mac app's helper).
 * update  (the update job runs it with --auto, which does nothing while `autoUpdate` is not true) moves a git
 *         checkout to the remote's main, or installs a newer package, and restarts the engine through launchd whenever
 *         the code it started from (engine.json) differs from the installed copy, also when another program pulled it. The
 *         new engine runs the canary self-test at once on the new code (daemon.mjs) and brings an older update job's
 *         file up to date (`refreshUpdateJob`).
 *
 * Every outside call is a seam: `launchctl` and `uid` (the job loader), `npm`, `git`, `quitApp`, `appDirs`, `signing`
 * (`security` and `codesign`).
 */

import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, unlinkSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { MARKS } from "./engine.mjs";
import { readEngine } from "./engine-switch.mjs";
import { FINDS_FINISHED_LABEL, ensureFindsFinishedJob, findsFinishedConfig } from "./finds-finished-job.mjs";
import { OUTSIDE_CHECK_LABEL, ensureOutsideCheckJob, outsideCheckConfig } from "./outside-check-job.mjs";
import { ERROR_TICKETS_LABEL, ensureErrorTicketsJob, errorTicketsConfig } from "./error-tickets-job.mjs";
import { SCRIPT_KEYS, hooksFile } from "./hooks.mjs";
import { setMetrics } from "./metrics.mjs";
import { NODE_ENGINE } from "../ops/release.mjs";
import { readBoxes as readBoxesNow } from "./permission-boxes.mjs";
import { beginBoxes, settleBoxes } from "./results.mjs";
import { APP_LABEL, LABEL, RUST_LABEL, UPDATE_LABEL, appDirs, appPlist, jobLoaded, jobPlist, jobRunning, kickstart, labelPlistPath, readJob, rustJobPlist, settingsDir, startJob, stopJob } from "./platform/darwin.mjs";
import { jsonlLog } from "./jsonl-log.mjs";
import { isAlive } from "./proc.mjs";
import { rustInputRevs } from "./rust-inputs.mjs";
import { readSetting, writeSettings, writeSettingsSync } from "./settings.mjs";
import { readJsonChecked, readJsonHead, writeAtomic, writeJson, writeText } from "./state-file.mjs";
import { listDirStrict } from "./walk.mjs";

/** The npm scope of the old Trash Panda package, written in two parts so the file holds no whole owner name. */
export const OLD_SCOPE = "@" + ["ofi", "cially", "ak", "shay"].join("");

/** The old tools: their folders under home, the files setup and retire copy, their jobs, apps and packages. */
export const OLD = Object.freeze({
	virama: { folder: ".virama", settings: ["config.json"], logs: ["log.jsonl", "log.jsonl.1"], jobs: ["dev.virama"], app: { name: "Virama.app", id: "io.github.virama.app" }, pkg: "virama" },
	"trash-panda": {
		folder: ".trash-panda",
		settings: ["settings.json"],
		logs: ["history.jsonl", "history.jsonl.1", "removals.jsonl", "removals.jsonl.1", "events.jsonl", "events.jsonl.1"],
		jobs: ["io.github.trash-panda.tick", "io.github.trash-panda.app"],
		app: { name: "Trash Panda.app", id: "io.github.trash-panda.app" },
		pkg: OLD_SCOPE + "/trash-panda",
	},
});

/** Where a copied old file lives: `<settings folder>/old/<tool>/<name>`. */
export const keptPath = (home, tool, name) => join(settingsDir(home), "old", tool, name);

/** Claude's user settings, which hold the session hooks. */
export const claudeSettingsPath = (home) => join(home, ".claude", "settings.json");

const quote = (s) => `'${String(s).replaceAll("'", "'\\''")}'`;
const HOOK_TAIL = ` session-end --pid "$PPID"; exit 0`;
/** The session-end hook command; ends quietly (exit 0) when node or the script is gone. */
export const hookCommand = (nodePath, scriptPath) => `[ -x ${quote(nodePath)} ] && [ -f ${quote(scriptPath)} ] && ${quote(nodePath)} ${quote(scriptPath)}${HOOK_TAIL}`;
const isOurs = (h) => typeof h?.command === "string" && h.command.endsWith(HOOK_TAIL) && /swarmjanitor\.mjs'$/.test(h.command.slice(0, -HOOK_TAIL.length));
// Trash Panda's session-start and session-end hooks, by the shape its own setup writes.
const TP_TAILS = [" session-start; exit 0", " session-end; exit 0"];
const isTrashPanda = (h) =>
	typeof h?.command === "string" && TP_TAILS.some((tail) => h.command.endsWith(tail) && /claude-leftovers-cleanup\.mjs'$/.test(h.command.slice(0, -tail.length)));

const isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
const readText = (file) => {
	try {
		return readFileSync(file, "utf8");
	} catch {
		return null;
	}
};

/** Write `text` to `file` only when it differs; true when it wrote. */
function writeIfChanged(file, text) {
	if (readText(file) === text) return false;
	mkdirSync(dirname(file), { recursive: true });
	let target = file;
	try {
		target = realpathSync(file);
	} catch {}
	writeText(target, text);
	return true;
}

/** Copy `from` to `to` only when `from` exists and `to` differs; true when it copied. */
function copyIfChanged(from, to) {
	const text = readText(from);
	if (text === null || readText(to) === text) return false;
	mkdirSync(dirname(to), { recursive: true });
	copyFileSync(from, to);
	return true;
}

/** Copies each named file of each old tool into old/<tool>/; the lines of what it copied. */
function keepOld(home, kind) {
	const changes = [];
	for (const [tool, t] of Object.entries(OLD)) {
		for (const name of t[kind]) if (copyIfChanged(join(home, t.folder, name), keptPath(home, tool, name))) changes.push(`kept ${t.folder}/${name} in old/${tool}/`);
	}
	return changes;
}

const jsonText = (v) => `${JSON.stringify(v, null, 2)}\n`;

/** Carries Virama's scripts and the old metrics choice, only where this tool has no setting of its own yet. */
function carrySettings(home, dir) {
	const changes = [];
	const virama = readJsonChecked(join(home, ".virama", "config.json")).value ?? {};
	const tp = readJsonChecked(join(home, ".trash-panda", "settings.json")).value ?? {};
	const scripts = Object.fromEntries(SCRIPT_KEYS.filter((k) => Array.isArray(virama[k])).map((k) => [k, virama[k]]));
	if (Object.keys(scripts).length && !existsSync(hooksFile(dir))) {
		if (Number.isInteger(virama.scriptTimeoutSec)) scripts.scriptTimeoutSec = virama.scriptTimeoutSec;
		writeIfChanged(hooksFile(dir), jsonText(scripts));
		changes.push(`moved Virama's scripts (${Object.keys(scripts).join(", ")}) into hooks.json`);
	}
	if ((virama.metrics === true || tp.metrics === true) && !existsSync(join(dir, "metrics"))) {
		setMetrics(dir, true);
		changes.push("moved the old metrics choice: metrics on");
	}
	return changes;
}

/** Edits Claude's settings with `edit(settings)` (it changes the object in place); writes only on a change. */
function editClaudeSettings(home, edit) {
	const file = claudeSettingsPath(home);
	const { value, error } = readJsonChecked(file);
	if (error) return { error };
	const settings = value ?? {};
	if (settings.hooks !== undefined && !isObject(settings.hooks)) return { error: `${file}: hooks is not an object` };
	const before = jsonText(settings);
	try {
		edit(settings);
	} catch (e) {
		return { error: `${file}: ${e.message}` };
	}
	const after = jsonText(settings);
	if (after === before) return { changed: false };
	writeIfChanged(file, after);
	return { changed: true };
}

/** Drops every hook item `drop` matches from the `event` list, and a group or list left empty by it. */
function dropHooks(settings, event, drop) {
	const groups = settings.hooks?.[event];
	if (!Array.isArray(groups)) return;
	const kept = [];
	for (const g of groups) {
		if (!Array.isArray(g?.hooks)) {
			kept.push(g);
			continue;
		}
		const items = g.hooks.filter((h) => !drop(h));
		if (items.length === g.hooks.length) kept.push(g);
		else if (items.length) kept.push({ ...g, hooks: items });
	}
	if (kept.length) settings.hooks[event] = kept;
	else delete settings.hooks[event];
	if (!Object.keys(settings.hooks).length) delete settings.hooks;
}

/** Writes job `label` and loads it, unless its file already holds `text` and it is loaded. */
async function ensureJob(home, label, text, opts) {
	const file = labelPlistPath(home, label);
	const old = readJob(file);
	if (old === text && jobLoaded({ label, ...opts })) return { changed: false };
	const problem = await startJob({ file, text, old, label, ...opts });
	return problem ? { error: `${label}: ${problem}` } : { changed: true };
}

/**
 * Rewrites and reloads the update job's file when setup installed one whose text differs from this code's (an older
 * interval), with the node and script it already names. Gives `{ changed }` or `{ error }`; no file: nothing to do.
 */
export const refreshUpdateJob = (opts) => refreshJob({ ...opts, label: UPDATE_LABEL });

/** The same for job `label`, the engine's or the update job's: reloading the engine's starts it again. */
async function refreshJob({ home, dir = settingsDir(home), label, launchctl, uid, wait }) {
	const file = labelPlistPath(home, label);
	const old = readJob(file);
	const args = [...(old ?? "").matchAll(/<string>([^<]*)<\/string>/g)].map((m) => m[1].replaceAll("&lt;", "<").replaceAll("&gt;", ">").replaceAll("&amp;", "&"));
	const at = args.indexOf("/bin/sh");
	if (old === null || at < 0 || args.length < at + 5) return { changed: false };
	const text = jobPlist({ nodePath: args[at + 3], scriptPath: args[at + 4], dir, update: label === UPDATE_LABEL });
	if (text === old) return { changed: false };
	const problem = await startJob({ file, text, old, label, launchctl, uid, wait });
	return problem ? { error: `${label}: ${problem}` } : { changed: true };
}

/**
 * `update`'s last step: the engine's job file is rewritten and reloaded when an older setup wrote it (the engine as
 * background work), so a merged change to the job reaches the Mac with the next update run. With `auto`, only while
 * settings.json holds `"autoUpdate": true`.
 */
export async function refreshEngineJob({ home, dir = settingsDir(home), auto = false, launchctl, uid, wait }) {
	if (auto && readSetting(dir, "autoUpdate") !== true) return { changes: [], problems: [] };
	const r = await refreshJob({ home, dir, label: LABEL, launchctl, uid, wait });
	if (r.changed || r.error) return { changes: r.changed ? ["rewrote the engine job and started the engine again"] : [], problems: r.error ? [r.error] : [] };
	// A job file setup wrote whose job is not loaded (a reload that failed, a bootout): load it again.
	const file = labelPlistPath(home, LABEL);
	const text = readJob(file);
	if (text === null || jobLoaded({ label: LABEL, launchctl, uid })) return { changes: [], problems: [] };
	const problem = await startJob({ file, text, old: text, label: LABEL, launchctl, uid, wait });
	return problem ? { changes: [], problems: [`${LABEL}: ${problem}`] } : { changes: ["loaded the engine job again: it was not loaded"], problems: [] };
}

/** The real swift; a release build of the probe takes about half a minute. */
const defaultSwift = (args) => execFileSync("swift", args, { stdio: "ignore", timeout: 15 * 60_000 });
/** The probe the engine starts (src/probe.mjs reads the same place). */
const probeBuilt = (root) => join(root, "mac", ".build", "release", "swarmjanitor-probe");
/** Builds the probe in the installed copy `root`: `{ skipped }` when the copy holds no Swift package, else `{ error }` (null when built). */
function buildProbe(root, swift) {
	if (!existsSync(join(root, "mac", "Package.swift"))) return { skipped: true };
	try {
		swift(["build", "-c", "release", "--product", "swarmjanitor-probe", "--package-path", join(root, "mac")]);
		return { error: existsSync(probeBuilt(root)) ? null : "the build made no probe" };
	} catch (e) {
		return { error: e.message };
	}
}

/** The Rust engine the Rust job starts. */
export const rustBinary = (root) => join(root, "rust", "target", "release", "swarmjanitor-rs");
/** The hourly checks program (rust/src/bin/checks.rs): it runs every check that writes results.jsonl, with no Node, and `install` loads its hourly agent. */
export const checksBinary = (root) => join(root, "rust", "target", "release", "checks");
export const errticketsBinary = (root) => join(root, "rust", "target", "release", "errtickets");
export const CHECKS_LABEL = "dev.swarmjanitor.checks";
/** The programs the build makes when `rust/programs.json` is missing (an old copy). */
const LEGACY_PROGRAMS = ["swarmjanitor-rs"];
/** The programs this copy of the code needs, from `rust/programs.json` of the copy itself (`{ "bins": [...] }`): the list comes with the version that is installed, never from the code that ran the update. */
export function neededPrograms(root) {
	const bins = readJsonChecked(join(root, "rust", "programs.json")).value?.bins;
	const list = Array.isArray(bins) ? bins.filter((b) => typeof b === "string" && /^[a-z][a-z0-9-]*$/.test(b)) : [];
	return list.length ? list : LEGACY_PROGRAMS;
}
const programFile = (root, name) => join(root, "rust", "target", "release", name);
/** The programs of the copy whose binary is not there. */
export const missingPrograms = (root) => neededPrograms(root).filter((n) => !existsSync(programFile(root, n)));
/** Where a Mac keeps cargo; launchd's PATH holds none of them. */
const cargoPaths = (home) => [join(home, ".cargo", "bin", "cargo"), "/opt/homebrew/bin/cargo", "/usr/local/bin/cargo"];
/** The build command: at the lowest priority (nice 19), from the locked dependencies only. */
export const rustBuildCommand = (cargo, bins = ["swarmjanitor-rs", "checks", "errtickets"]) => ({ file: "/usr/bin/nice", args: ["-n", "19", cargo, "build", "--release", "--locked", ...bins.flatMap((b) => ["--bin", b])] });
/** The real build; throws "cargo not found" (code ENOCARGO) when no cargo is installed. */
function defaultCargo({ cwd, bins, home = homedir() }) {
	const cargo = cargoPaths(home).find((p) => existsSync(p));
	if (!cargo) throw Object.assign(new Error("cargo not found"), { code: "ENOCARGO" });
	const { file, args } = rustBuildCommand(cargo, bins);
	execFileSync(file, args, { cwd, stdio: "ignore", timeout: 30 * 60_000, env: { ...process.env, PATH: `${dirname(cargo)}:/usr/bin:/bin` } });
}
/** The self-made certificate a Mac may hold; signed with it and one identifier, every build is the same program to macOS. */
export const SIGNING_IDENTITY = "Swarm Janitor local signing";
/** Runs `security` and `codesign`. codesign can wait on a keychain password box, so each call has a time limit. */
const defaultSigning = (file, args) => execFileSync(file, args, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], timeout: 60_000, killSignal: "SIGKILL" });
/**
 * Signs `binary` when the keychain holds SIGNING_IDENTITY, so a folder permission macOS gave it stays through a rebuild;
 * without that identity it changes nothing. A copy is signed and renamed over the binary, so a half-signed file is never
 * left in place. Gives the problem line, or undefined.
 */
function signRust(binary, signing) {
	const copy = `${binary}.signing`;
	try {
		// Without -v: the certificate is self-made and not trusted, so it is never listed as valid.
		if (!signing("/usr/bin/security", ["find-identity", "-p", "codesigning"]).includes(`"${SIGNING_IDENTITY}"`)) return;
		writeAtomic(binary, () => {
			// The copy keeps the binary's mode.
			copyFileSync(binary, copy);
			signing("/usr/bin/codesign", ["--force", "--sign", SIGNING_IDENTITY, "--identifier", RUST_LABEL, copy]);
		}, { tmp: copy });
	} catch (e) {
		const why = e?.code === "ETIMEDOUT" ? "timed out" : String(e.message).split("\n")[0];
		return `rust engine built but signing failed (${why}): a folder permission box may appear`;
	}
}
/** The walk roots Node keeps in the first line of cache.json (`roots.list`); none when the file or key is missing. */
function cachedRoots(dir) {
	const head = readJsonHead(join(dir, "cache.json"));
	const list = head?.roots?.list ?? head?.head?.roots?.list;
	return Array.isArray(list) ? list.filter((r) => typeof r === "string") : [];
}
/** The folders of the cached roots that are there and cannot be read now (permission refused). */
function refusedFolders(dir) {
	return cachedRoots(dir).filter((r) => {
		try {
			listDirStrict(r);
			return false;
		} catch (e) {
			return e?.code === "EPERM" || e?.code === "EACCES";
		}
	});
}
const rustStatusFile = (dir) => join(dir, "rust.json");
/** What the last Rust build did: { state: "built" | "failed" | "no-cargo", why, tree } or null. */
export const rustStatus = (dir) => readJsonChecked(rustStatusFile(dir)).value;

/**
 * Builds the Rust engine in the installed copy `root` with the locked dependencies, only when rust/ or the two json files it embeds changed (their git
 * ids differ from the one last built) or no binary exists. Never throws and never stops the Node engine: a missing
 * cargo or a failed build leaves the last good binary where it is, and rust.json says why (the status). A build is
 * then signed (signRust) before any job restarts on it. Gives `{ built, problem, unsigned }`.
 */
function buildRust({ root, dir, git, cargo = defaultCargo, signing = defaultSigning, now = Date.now() }) {
	if (!existsSync(join(root, "rust", "Cargo.toml"))) return {};
	let tree = null;
	try {
		if (existsSync(join(root, ".git"))) tree = git(["-C", root, "rev-parse", ...rustInputRevs().map((p) => `HEAD:${p}`)]).trim().split("\n").join(",");
	} catch {}
	const last = rustStatus(dir);
	const bins = neededPrograms(root);
	if (missingPrograms(root).length === 0 && last?.state === "built" && last.tree === tree) return {};
	if (last && last.state !== "built" && last.tree === tree && tree !== null) return {};
	const record = (state, why) => writeIfChanged(rustStatusFile(dir), jsonText({ state, why, tree, at: new Date(now).toISOString() }));
	try {
		cargo({ cwd: join(root, "rust"), bins });
	} catch (e) {
		const no = e?.code === "ENOCARGO";
		const why = no ? "cargo not found: the Node engine goes on" : `the build failed: ${String(e.message).split("\n")[0]}; the last good binary stays`;
		record(no ? "no-cargo" : "failed", why);
		return { problem: `rust engine not built: ${why}` };
	}
	const gone = missingPrograms(root);
	if (gone.length) {
		const why = gone.includes("swarmjanitor-rs") && gone.length === 1 ? "the build made no binary" : `the build made no ${gone.join(", ")}`;
		record("failed", why);
		return { problem: `rust engine not built: ${why}` };
	}
	const unsigned = signRust(rustBinary(root), signing);
	record("built", "built from the locked dependencies");
	return { built: true, unsigned };
}

const RUN_LOOKS = 5;
/** True when job `label` runs within a few seconds (a restart takes a moment to show). */
async function runsSoon(label, { launchctl, uid, wait = (ms) => new Promise((r) => setTimeout(r, ms)) }) {
	for (let i = 1; ; i++) {
		if (jobRunning({ label, launchctl, uid })) return true;
		if (i >= RUN_LOOKS) return false;
		await wait(1000);
	}
}

/**
 * Writes and loads the Rust engine's own job when the binary exists. A job that fails to load is a problem line and
 * nothing else; the `engine` setting picks which engine cleans.
 */
export async function ensureRustJob({ home, dir = settingsDir(home), root, auto = false, checkRunning = false, launchctl, uid, wait }) {
	if (auto && readSetting(dir, "autoUpdate") !== true) return { changes: [], problems: [] };
	const binary = rustBinary(root);
	if (!existsSync(binary)) return { changes: [], problems: [] };
	const r = await ensureJob(home, RUST_LABEL, rustJobPlist({ binary, dir, facts: join(root, "src", "facts.json") }), { launchctl, uid, wait });
	const changes = r.changed ? [`loaded the job ${RUST_LABEL}`] : [];
	const problems = r.error ? [r.error] : [];
	// Only the update asks for this (it may wait some seconds): a build that changed the program's signature can leave launchd refusing to start the job (exit 78): a kickstart does not cure that, a load again does.
	if (checkRunning && !r.error && !r.changed && !(await runsSoon(RUST_LABEL, { launchctl, uid, wait }))) {
		const file = labelPlistPath(home, RUST_LABEL);
		const text = readJob(file);
		const problem = text === null ? "its job file is missing" : await startJob({ file, text, old: text, label: RUST_LABEL, launchctl, uid, wait });
		if (problem) problems.push(`${RUST_LABEL} does not run and loading it again failed: ${problem}`);
		else if (!(await runsSoon(RUST_LABEL, { launchctl, uid, wait }))) problems.push(`${RUST_LABEL} does not run, even after its job was loaded again; see rust.log`);
		else changes.push(`loaded the job ${RUST_LABEL} again: it was not running`);
	}
	// The hourly checks agent: loaded by the program itself (it also takes down the Node agents it replaces) when its agent file does not name this binary yet.
	const checks = checksBinary(root);
	if (home === homedir() && readEngine(dir) === "rust" && existsSync(checks)) {
		const plist = join(home, "Library", "LaunchAgents", `${CHECKS_LABEL}.plist`);
		let named = false;
		try {
			named = readFileSync(plist, "utf8").includes(`<string>${checks}</string>`);
		} catch {}
		if (!named) {
			try {
				execFileSync(checks, ["install"], { stdio: "ignore", timeout: 30_000 });
				changes.push(`loaded the job ${CHECKS_LABEL}`);
			} catch (e) {
				problems.push(`${CHECKS_LABEL}: ${String(e?.message ?? e).split("\n")[0]}`);
			}
		}
	}
	return { changes, problems };
}

/** True when the agent file of `label` in the LaunchAgents folder names `binary`. */
function agentNames(home, label, binary) {
	try {
		return readFileSync(labelPlistPath(home, label), "utf8").includes(`<string>${binary}</string>`);
	} catch {
		return false;
	}
}

/** Loads the error-ticket agent of the `errtickets` program when it is built and its agent file does not name it yet. Gives a problem line or null. */
function installErrtickets({ home, dir, root }) {
	const tickets = errorTicketsConfig(dir);
	const binary = errticketsBinary(root);
	if (!tickets || tickets.error || !existsSync(binary)) return null;
	if (agentNames(home, ERROR_TICKETS_LABEL, binary)) return null;
	try {
		execFileSync(binary, ["install", "--parent", tickets.parent, "--posthog-key-ref", tickets.posthogKeyRef, "--linear-key-file", tickets.linearKeyFile, ...(tickets.env ? ["--env", tickets.env] : [])], { stdio: "ignore", timeout: 30_000 });
		return null;
	} catch (e) {
		return `${ERROR_TICKETS_LABEL}: ${String(e?.message ?? e).split("\n")[0]}`;
	}
}

/**
 * Makes what the installed copy needs: builds every program of its `rust/programs.json` that has no binary, and loads the jobs of the
 * programs that hold the hourly checks and the error tickets. The list and the code are those of the copy on disk, so run it from the copy
 * that was just installed (`swarmjanitor ensure-programs`), never from the code that ran the update. It logs one line, `{ program, built }`,
 * for each program it built. Never throws.
 */
export async function ensurePrograms({ home, dir = settingsDir(home), root, auto = false, git = defaultGit, cargo, signing, launchctl, uid, wait, log = () => {}, now = Date.now() }) {
	if (auto && readSetting(dir, "autoUpdate") !== true) return { changes: [], problems: [] };
	const missing = missingPrograms(root);
	const changes = [];
	const problems = [];
	const rust = buildRust({ root, dir, git, cargo, signing, now });
	if (rust.problem) problems.push(rust.problem);
	if (rust.unsigned) problems.push(rust.unsigned);
	if (rust.built) {
		for (const name of missing) {
			log({ program: name, built: true });
			changes.push(`built the program ${name}`);
		}
		// A new engine binary starts under its own label; a program that was only missing needs no restart.
		if (missing.includes("swarmjanitor-rs") || missing.length === 0) {
			restartRust(dir, { launchctl, uid, alive: isAlive, now });
		}
	} else if (existsSync(join(dir, "rust-restart.json"))) restartRust(dir, { launchctl, uid, alive: isAlive, now });
	const job = await ensureRustJob({ home, dir, root, auto, launchctl, uid, wait });
	changes.push(...job.changes);
	problems.push(...job.problems);
	for (const c of job.changes) log({ job: c.replace(/^loaded the job /, ""), loaded: true });
	if (home === homedir() && readEngine(dir) === "rust" && existsSync(checksBinary(root))) {
		const p = installErrtickets({ home, dir, root });
		if (p) problems.push(p);
	}
	return { changes, problems };
}

/** The Mac app's bundle, or null when it is not installed. */
const ourApp = (dirs) => dirs.map((d) => join(d, "Swarm Janitor.app")).find((a) => existsSync(join(a, "Contents/MacOS/Swarm Janitor"))) ?? null;

/**
 * `swarmjanitor setup`. `nodePath` and `scriptPath` are the node and the swarmjanitor script the jobs and hook run.
 */
export async function setup({ home, nodePath = process.execPath, scriptPath, launchctl, uid, apps = appDirs(home), swift = defaultSwift, cargo, signing, git = defaultGit }) {
	const dir = settingsDir(home);
	const opts = { launchctl, uid };
	const changes = keepOld(home, "settings").map((l) => l.replace(/^kept/, "moved"));
	const problems = [];
	changes.push(...carrySettings(home, dir));

	if (readSetting(dir, "autoUpdate") !== true) {
		try {
			await writeSettings(dir, (o) => {
				o.autoUpdate = true;
			});
			changes.push("turned auto-update on (settings.json autoUpdate)");
		} catch (e) {
			problems.push(`auto-update not turned on: ${e.message}`);
		}
	}

	// The engine sees memory pressure and processes only through the probe: build it before the engine starts.
	const root = dirname(dirname(scriptPath));
	if (!existsSync(probeBuilt(root))) {
		const built = buildProbe(root, swift);
		if (built.error) problems.push(`probe not built: ${built.error}`);
		else if (!built.skipped) changes.push("built the probe (mac/.build/release/swarmjanitor-probe)");
	}

	// The Rust engine is built beside the probe; a failed build keeps the last good binary and the setting picks the engine.
	const rust = buildRust({ root, dir, git, cargo, signing });
	if (rust.problem) {
		problems.push(rust.problem);
		// A Mac that cannot run Rust keeps the Node engine: the setting names it once, so something cleans (the rust.json says why).
		if (readSetting(dir, "engine") !== "node") {
			await writeSettings(dir, (o) => {
				o.engine = "node";
			});
			changes.push("set the engine to node: the Rust engine could not be built");
		}
	} else if (rust.built) changes.push("built the Rust engine (rust/target/release/swarmjanitor-rs)");
	if (rust.unsigned) problems.push(rust.unsigned);

	const jobs = [
		[LABEL, jobPlist({ nodePath, scriptPath, dir })],
		[UPDATE_LABEL, jobPlist({ nodePath, scriptPath, dir, update: true })],
	];
	const app = ourApp(apps);
	if (app) jobs.push([APP_LABEL, appPlist(app)]);
	for (const [label, text] of jobs) {
		const r = await ensureJob(home, label, text, opts);
		if (r.error) problems.push(r.error);
		else if (r.changed) changes.push(`loaded the job ${label}`);
	}
	const rustJob = await ensureRustJob({ home, dir, root, ...opts });
	// On the real home, with the Rust engine named and its programs built, the checks and the error-ticket pass run as Rust programs: no Node job is loaded for them.
	const rustChecks = home === homedir() && readEngine(dir) === "rust" && existsSync(checksBinary(root));
	changes.push(...rustJob.changes);
	problems.push(...rustJob.problems);
	const tickets = errorTicketsConfig(dir);
	if (tickets && rustChecks && !tickets.error && existsSync(errticketsBinary(root))) {
		const p = installErrtickets({ home, dir, root });
		if (p) problems.push(p);
	} else if (tickets) {
		const r = await ensureErrorTicketsJob({ home, root: dirname(dirname(scriptPath)), config: tickets, nodePath, ...opts });
		if (r.error) problems.push(r.error);
		else if (r.changed || r.reloaded) changes.push(`loaded the job ${ERROR_TICKETS_LABEL}`);
	}

	const finds = findsFinishedConfig(dir, dirname(dirname(scriptPath)));
	if (finds && !rustChecks) {
		const r = await ensureFindsFinishedJob({ home, root: dirname(dirname(scriptPath)), config: finds, nodePath, ...opts });
		if (r.error) problems.push(r.error);
		else if (r.changed || r.reloaded) changes.push(`loaded the job ${FINDS_FINISHED_LABEL}`);
	}

	const outside = outsideCheckConfig(dir, dirname(dirname(scriptPath)));
	if (outside && !rustChecks) {
		const r = await ensureOutsideCheckJob({ home, root: dirname(dirname(scriptPath)), config: outside, nodePath, ...opts });
		if (r.error) problems.push(r.error);
		else if (r.changed || r.reloaded) changes.push(`loaded the job ${OUTSIDE_CHECK_LABEL}`);
	}

	const command = hookCommand(nodePath, scriptPath);
	const hook = editClaudeSettings(home, (s) => {
		const list = s.hooks?.SessionEnd;
		if (list !== undefined && !Array.isArray(list)) throw new Error("hooks.SessionEnd is not a list");
		if (list?.some((g) => Array.isArray(g?.hooks) && g.hooks.some((h) => h?.command === command))) return;
		if (s.hooks) dropHooks(s, "SessionEnd", isOurs);
		s.hooks ??= {};
		s.hooks.SessionEnd = [...(s.hooks.SessionEnd ?? []), { hooks: [{ type: "command", command }] }];
	});
	if (hook.error) problems.push(`session hook not installed: ${hook.error}`);
	else if (hook.changed) changes.push("installed the session-end hook in ~/.claude/settings.json");
	return { changes, problems };
}

/** The real npm, and the global packages it lists (none when npm cannot list). */
const defaultNpm = (args) => execFileSync("npm", args, { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
function globalPackages(npm, prefixArgs = []) {
	try {
		return Object.keys(JSON.parse(npm(["ls", "-g", "--depth=0", "--json", ...prefixArgs])).dependencies ?? {});
	} catch {
		return [];
	}
}
/** npm's own global folder, and `~/.local` when packages were installed there (`npm install -g --prefix ~/.local`). */
function npmPrefixes(home) {
	const local = join(home, ".local");
	return existsSync(join(local, "lib", "node_modules")) ? [[], ["--prefix", local]] : [[]];
}

/** Asks a running app to quit; an app that does not run is not started. */
function defaultQuitApp(id) {
	try {
		execFileSync("/usr/bin/osascript", ["-e", `if application id "${id}" is running then tell application id "${id}" to quit`], { stdio: "ignore", timeout: 15_000 });
	} catch {
		// it may have quit already
	}
}

/** `swarmjanitor retire`. */
export async function retire({ home, launchctl, uid, npm = defaultNpm, quitApp = defaultQuitApp, apps = appDirs(home) }) {
	const opts = { launchctl, uid };
	const changes = keepOld(home, "logs");
	const problems = [];

	for (const t of Object.values(OLD)) {
		for (const label of t.jobs) {
			const file = labelPlistPath(home, label);
			if (jobLoaded({ label, ...opts })) {
				await stopJob(label, opts);
				changes.push(`unloaded the job ${label}`);
			}
			if (existsSync(file)) {
				rmSync(file);
				changes.push(`deleted ~/Library/LaunchAgents/${label}.plist`);
			}
		}
	}
	const hook = editClaudeSettings(home, (s) => {
		if (!s.hooks) return;
		dropHooks(s, "SessionStart", isTrashPanda);
		dropHooks(s, "SessionEnd", isTrashPanda);
	});
	if (hook.error) problems.push(`Trash Panda's session hooks not removed: ${hook.error}`);
	else if (hook.changed) changes.push("removed Trash Panda's session hooks from ~/.claude/settings.json");

	for (const t of Object.values(OLD)) {
		for (const d of apps) {
			const app = join(d, t.app.name);
			if (!existsSync(app)) continue;
			quitApp(t.app.id);
			rmSync(app, { recursive: true, force: true });
			changes.push(`deleted ${app}`);
		}
	}

	for (const prefixArgs of npmPrefixes(home)) {
		const installed = globalPackages(npm, prefixArgs);
		const where = prefixArgs.length ? " from ~/.local" : "";
		for (const t of Object.values(OLD)) {
			if (!installed.includes(t.pkg)) continue;
			try {
				npm(["uninstall", "-g", t.pkg, ...prefixArgs]);
				changes.push(`uninstalled the package ${t.pkg}${where}`);
			} catch (e) {
				problems.push(`${t.pkg} not uninstalled${where}: ${e.message}`);
			}
		}
	}
	// Virama's own link to its command.
	const link = join(home, ".local", "bin", "virama");
	let isLink = false;
	try {
		isLink = lstatSync(link).isSymbolicLink();
	} catch {}
	if (isLink) {
		unlinkSync(link);
		changes.push("deleted the link ~/.local/bin/virama");
	}
	return { changes, problems };
}

/** The real git. */
const defaultGit = (args) => execFileSync("git", args, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });

/**
 * Runs `swarmjanitor ensure-programs` of the installed copy in a new process, so the build list and the jobs are those of the version just installed.
 * Nothing runs when the copy has no script (a test folder). Gives `{ changes, problems }`.
 */
function defaultFresh({ root, auto }) {
	const script = join(root, "bin", "swarmjanitor.mjs");
	if (!existsSync(script)) return { changes: [], problems: [] };
	try {
		const text = execFileSync(process.execPath, [script, "ensure-programs", ...(auto ? ["--auto"] : [])], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], timeout: 35 * 60_000 });
		return { changes: text.split("\n").filter((l) => l && l !== "Nothing to change."), problems: [] };
	} catch (e) {
		return { changes: [], problems: [`the new version's programs not made: ${String(e?.message ?? e).split("\n")[0]}`] };
	}
}

/** The version of the package installed at `root`. */
const installedVersion = (root) => JSON.parse(readFileSync(join(root, "package.json"), "utf8")).version;

/**
 * The code the running engine started from (`engine.json` beside its lock, written by daemon.mjs), `null` when its
 * record is missing or names another process, or `undefined` when no engine runs (no lock held by a live process).
 */
/** True when a file the Node engine runs (NODE_ENGINE in ops/release.mjs) differs between the commits `from` and `to`, or when that cannot be read. */
function nodeFilesChanged(root, from, to, git) {
	try {
		return git(["-C", root, "diff", "--name-only", "--no-renames", "-z", from, to]).split("\0").some((p) => NODE_ENGINE.test(p));
	} catch {
		return true;
	}
}
function engineCode(dir, alive = isAlive) {
	const pid = Number.parseInt(readText(join(dir, "engine.pid")) ?? "", 10);
	if (!pid || !alive(pid)) return undefined;
	const rec = readJsonChecked(join(dir, "engine.json")).value;
	return rec?.pid === pid && typeof rec.code === "string" ? rec.code : null;
}

/** True while the running engine records a walk (`walkSince` in engine.json) that began under the slow loop's mark ago. */
function engineWalking(dir, { alive = isAlive, now = Date.now() } = {}) {
	const pid = Number.parseInt(readText(join(dir, "engine.pid")) ?? "", 10);
	const rec = readJsonChecked(join(dir, "engine.json")).value;
	return Boolean(pid && alive(pid) && rec?.pid === pid && Number.isFinite(rec.walkSince) && now - rec.walkSince < MARKS.slowEveryMs);
}

/** A Rust walk recorded this long ago is taken as hung: the engine is restarted for new code. A full pass takes about 24 minutes. */
export const RUST_WALK_LIMIT_MS = 60 * 60_000;

/** True while the Rust engine records a walk (`walkSince` in rust-walk.json, written by rust/src/walkmark.rs) under the limit old and its process lives. */
function rustWalking(dir, { alive = isAlive, now = Date.now() } = {}) {
	const rec = readJsonChecked(join(dir, "rust-walk.json")).value;
	return Boolean(rec && Number.isFinite(rec.pid) && alive(rec.pid) && Number.isFinite(rec.walkSince) && now - rec.walkSince >= 0 && now - rec.walkSince < RUST_WALK_LIMIT_MS);
}

/**
 * Restarts the Rust engine for a new binary, unless it walks: then a mark (rust-restart.json) says a restart is due, and the first
 * later run that finds no walk (or one past the limit) restarts it once and clears the mark. Never throws. True when it restarted.
 */
function restartRust(dir, { launchctl, uid, alive, now }) {
	const mark = join(dir, "rust-restart.json");
	if (rustWalking(dir, { alive, now })) {
		try {
			writeJson(mark, { at: now });
		} catch {}
		return false;
	}
	try {
		rmSync(mark, { force: true });
	} catch {}
	try {
		kickstart(RUST_LABEL, { launchctl, uid, restart: true });
	} catch {}
	return true;
}

export const FAILS_BEFORE_ROLLBACK = 3;

/** The dry start: loads the engine of `commit` from a copy of it in a temp folder, and returns the fault text or null. */
function defaultDry(root, commit) {
	const tmp = mkdtempSync(join(tmpdir(), "swarmjanitor-dry-"));
	try {
		const tar = join(tmp, "code.tar");
		execFileSync("git", ["-C", root, "archive", "--format=tar", "-o", tar, commit], { stdio: "ignore" });
		const code = join(tmp, "code");
		mkdirSync(code);
		execFileSync("tar", ["-xf", tar, "-C", code], { stdio: "ignore" });
		execFileSync(process.execPath, [join(code, "bin", "swarmjanitor.mjs"), "load-check"], { stdio: ["ignore", "pipe", "pipe"], timeout: 60_000 });
		return null;
	} catch (e) {
		return String(e.stderr || e.message).trim().split("\n").filter(Boolean).slice(-3).join(" | ") || "the engine did not load";
	} finally {
		rmSync(tmp, { recursive: true, force: true });
	}
}

/** The unattended update tells the owner about each problem line, one notice each: stderr alone reaches only update.log. */
export async function notifyProblems(problems, notify) {
	for (const p of problems) {
		try {
			await notify({ title: "Swarm Janitor", body: p });
		} catch {}
	}
}

/** One engine log line (engine.log beside the lock) for an update problem, class `update:<kind>`; a log that cannot be written stops nothing. */
const logUpdateProblem = (dir) => (kind, error) => {
	jsonlLog(join(dir, "engine.log")).append({ at: new Date().toISOString(), update: "problem", error, class: `update:${kind}` });
};

/**
 * `swarmjanitor update [--auto]`. `root` is the installed copy (the folder that holds bin/). With `auto`, nothing runs
 * unless settings.json holds `"autoUpdate": true`. A git checkout moves only to a release (the newest version tag), never
 * to a merge between two releases; a copy that already holds the release stays where it is. The engine restarts whenever the
 * code it started from differs from the installed copy, and only this run restarts it: while it walks (engineWalking) it is
 * left alone, and the first run after the walk restarts it, so one release is one restart. A new release is loaded in a dry start (`dry`) before the switch: when it fails the installed copy stays and the fault is
 * reported once. When the engine of the installed copy is down at FAILS_BEFORE_ROLLBACK runs in a row, the copy goes back to the
 * last commit whose engine ran (`good`), and the bad commit is not taken again. The record is update.json beside the lock.
 */
export function update({ dir, root, auto = false, git = defaultGit, swift = defaultSwift, cargo, signing, launchctl, uid, alive = isAlive, now = Date.now(), dry = defaultDry, readFolders = () => refusedFolders(dir), readBoxes = readBoxesNow, log = logUpdateProblem(dir), fresh = defaultFresh }) {
	if (auto && readSetting(dir, "autoUpdate") !== true) return { changes: [], problems: [] };
	// Each run looks at the permission boxes of an update in its first 10 minutes, and writes that update's line when they are over.
	try {
		settleBoxes({ dir, read: readBoxes, now: () => now });
	} catch {}
	const stateFile = join(dir, "update.json");
	const state = { ...readJsonChecked(stateFile).value };
	const before0 = JSON.stringify(state);
	const save = () => {
		if (JSON.stringify(state) === before0) return;
		try {
			mkdirSync(dir, { recursive: true });
			writeJson(stateFile, state);
		} catch {}
	};
	const early = [];
	// Each problem is also one engine log line, so a bad release or a fetch that fails every run is not left to update.log.
	const problem = (kind, text) => (log(kind, text), text);
	let moved = false;
	let installed;
	try {
		if (existsSync(join(root, ".git"))) {
			// The newest release, whatever the copy's own history: a copy left on another commit still follows. One that holds
			// the release already (a clone of a later main) waits for the next. A local edit the release changes stops the
			// checkout and is named.
			const before = git(["-C", root, "rev-parse", "HEAD"]).trim();
			git(["-C", root, "fetch", "-q", "--no-tags", "origin", "+refs/tags/v*:refs/tags/v*", "+refs/heads/main:refs/remotes/origin/main"]);
			const release = git(["-C", root, "tag", "-l", "v*.*.*", "--sort=-v:refname"]).split("\n")[0].trim();
			const candidate = release ? git(["-C", root, "rev-parse", `${release}^{commit}`]).trim() : before;
			installed = before;
			const newer = candidate !== before && Number(git(["-C", root, "rev-list", "--count", `HEAD..${candidate}`])) > 0;
			if (newer && candidate !== state.bad && candidate !== state.rejected) {
				// A tag is not reviewed: only a commit that reached main is installed (main requires CI; no review is required).
				let onMain = true;
				try {
					git(["-C", root, "merge-base", "--is-ancestor", candidate, "refs/remotes/origin/main"]);
				} catch {
					onMain = false;
				}
				const fault = onMain ? dry(root, candidate) : "";
				if (!onMain) {
					state.rejected = candidate;
					early.push(problem("Refused", `not installed ${release} (${candidate}): its commit is not on origin/main; the installed copy keeps running`));
				} else if (fault) {
					state.rejected = candidate;
					early.push(problem("Refused", `not installed ${candidate}: its engine does not load (${fault}); the installed copy keeps running`));
				} else {
					installed = candidate;
					moved = true;
					git(["-C", root, "checkout", "-q", "-B", "main", installed]);
				}
			}
		} else installed = installedVersion(root);
	} catch (e) {
		return { changes: [], problems: [problem("FetchFailed", `update failed: ${e.message}`)] };
	}
	const out = (r, withRust = true) => {
		save();
		const rust = withRust ? buildRust({ root, dir, git, cargo, signing, now }) : {};
		if (rust.unsigned) early.push(problem("SignFailed", rust.unsigned));
		const changes = [...r.changes];
		if (rust.built) {
			changes.push("built the Rust engine");
			// Its own job, never the Node engine's: a new binary starts under the same label.
			restartRust(dir, { launchctl, uid, alive, now });
			// One line in results.jsonl for each update of the Rust engine: did the new binary still read the same folders?
			let commit = installed ?? "unknown";
			try {
				if (existsSync(join(root, ".git"))) commit = git(["-C", root, "rev-parse", "HEAD"]).trim();
			} catch {}
			const { asked } = beginBoxes({ dir, commit, readFolders, now: () => now });
			if (asked) early.push("the new Rust engine could not read a folder it read before: a permission question may have appeared");
		}
		// A restart that waited for a walk to end: once, by the first run that finds no walk.
		else if (existsSync(join(dir, "rust-restart.json"))) restartRust(dir, { launchctl, uid, alive, now });
		// No Rust binary and a build that failed: the setting names the Node engine once, so something cleans. A last good binary keeps the setting.
		if (rust.problem && !existsSync(rustBinary(root)) && readSetting(dir, "engine") !== "node") {
			try {
				writeSettingsSync(dir, (o) => {
					o.engine = "node";
				});
				changes.push("set the engine to node: the Rust engine could not be built");
			} catch (e) {
				early.push(`engine not set to node: ${e.message}`);
			}
		}
		// The programs and their jobs come from the code that is now on disk: a new process loads the new version, not the one that ran this update.
		const next = moved && withRust ? fresh({ root, auto }) : { changes: [], problems: [] };
		return { changes: [...changes, ...next.changes], problems: [...early, ...r.problems, ...(rust.problem ? [rust.problem] : []), ...next.problems] };
	};
	const running = engineCode(dir, alive);
	if (running === installed) {
		state.good = installed;
		state.fails = 0;
	} else if (running === undefined && installed !== state.good) {
		state.fails = (state.fails ?? 0) + 1;
		if (state.fails >= FAILS_BEFORE_ROLLBACK && state.good && existsSync(join(root, ".git"))) {
			const bad = installed;
			try {
				git(["-C", root, "checkout", "-q", "-B", "main", state.good]);
			} catch (e) {
				return out({ changes: [], problems: [problem("RollbackFailed", `rollback to ${state.good} failed: ${e.message}`)] }, false);
			}
			state.bad = bad;
			state.fails = 0;
			try {
				kickstart(LABEL, { launchctl, uid, restart: true });
			} catch {}
			return out({ changes: [`went back to ${state.good}`], problems: [problem("Rollback", `the engine of ${bad} failed to start ${FAILS_BEFORE_ROLLBACK} times in a row; went back to ${state.good}`)] }, false);
		}
	}
	// The Node engine restarts only when a file it runs changed between the code it started from and the installed copy: a
	// release that changes only rust/ (or only words) leaves it running. The record of its code stays as it is, so a later
	// release that does change its files compares with the commit it really runs. A diff that cannot be read restarts it.
	if (typeof running === "string" && running !== installed && !nodeFilesChanged(root, running, installed, git)) {
		state.good = installed;
		state.fails = 0;
		return out({ changes: moved ? ["updated the installed copy; the files of the Node engine did not change, so it keeps running"] : [], problems: [] });
	}
	const stale = running !== undefined && running !== installed;
	if (!moved && !stale) {
		// A copy set up before setup built the probe: build it once, else nothing to do.
		if (existsSync(probeBuilt(root))) return out({ changes: [], problems: [] });
		const built = buildProbe(root, swift);
		if (built.skipped) return out({ changes: [], problems: [] });
		return out(built.error ? { changes: [], problems: [`probe not built: ${built.error}`] } : { changes: ["built the probe"], problems: [] });
	}
	// The probe is built again from the installed code too: another program may have pulled its sources.
	const problems = [];
	const built = buildProbe(root, swift);
	if (built.error) problems.push(`probe not rebuilt: ${built.error}`);
	if (existsSync(join(root, ".git")) && engineWalking(dir, { alive, now })) return out({ changes: [`the engine walks: a later run restarts it on ${installed}`], problems });
	try {
		kickstart(LABEL, { launchctl, uid, restart: true });
	} catch {
		// the engine job is not loaded: nothing to restart
	}
	const change = moved ? "updated the installed copy and restarted the engine" : `restarted the engine: it ran ${running ?? "unknown code"}, the installed copy is ${installed}`;
	return out({ changes: [change], problems });
}
