/**
 * src/protected.mjs — what no rule ever touches. The judge asks both before any rule's own checks (src/judge.mjs).
 *
 *   Never reached, in code: no setting changes it. The Downloads folder, the Trash, browser profiles, app data and
 *   Claude's session history. A rule's folder inside one of them, or holding one, is kept.
 *
 *   The protected list, in the rules config: processes no rule ends or pauses. The shipped list (`protected` in src/facts.json)
 *   holds the owner's apps, open sessions and the Outcome Factory engine. The user adds apps under `protected` in
 *   rules.json, read again whenever it changes (src/rules.mjs). The user's file only adds to the shipped list, so
 *   quitting the owner's own apps is never an act.
 *
 * A list entry is an object: `name`, `about`, and one way to match a process:
 *   app       "*": a program in an Applications folder, not started headless (a headless browser is a tool's, not an
 *             app the owner opened); a name: a program inside `<name>.app`, or a program named `<name>`
 *   program   a pattern on the program and its first argument (each path part), never the rest of the command line
 *   command   a pattern on the whole command line
 *   tree      true: every process under a match is protected too
 *   path      a folder of the user's: it, all inside it and a folder that holds it are never removed, and a process
 *             whose command line names it is never touched
 * A user's entry is an app name (`"Notes Plus"` is `{ name: "Notes Plus", app: "Notes Plus" }`) or a folder path that
 * starts with `/` or `~/`.
 */

import { readFileSync, realpathSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { splitExe } from "./names.mjs";
import { pidMap } from "./proc.mjs";

// ── never reached ───────────────────────────────────────────────────────────

const BROWSERS = ["Google/Chrome", "Google/Chrome Beta", "Google/Chrome Canary", "Chromium", "BraveSoftware", "Microsoft Edge", "Arc", "Vivaldi", "Firefox", "zen"];

/** The folders no rule reaches, each with its name; the more exact first. */
function neverReachedRoots({ home = homedir(), env = process.env } = {}) {
	const lib = join(home, "Library");
	const claude = [...new Set([join(home, ".claude"), env.CLAUDE_CONFIG_DIR].filter(Boolean))];
	return [
		["Downloads", join(home, "Downloads")],
		["the Trash", join(home, ".Trash")],
		...BROWSERS.map((b) => ["a browser profile", join(lib, "Application Support", b)]),
		["a browser profile", join(lib, "Safari")],
		["a browser profile", join(lib, "Containers/com.apple.Safari")],
		["a browser profile", join(lib, "Mozilla")],
		["app data", join(lib, "Application Support")],
		["app data", join(lib, "Containers")],
		["app data", join(lib, "Group Containers")],
		["app data", "/Library/Application Support"],
		...claude.flatMap((c) => ["projects", "history.jsonl", "sessions"].map((f) => ["Claude session history", join(c, f)])),
	];
}

// A Trash folder of any volume.
const TRASH = /\/\.Trash(?:es)?(?:\/|$)/i;

// macOS folders compare without case.
const key = (p) => (p.length > 1 ? p.replace(/\/+$/, "") : p).toLowerCase();
const inOrEqual = (a, b) => a === b || a.startsWith(b === "/" ? "/" : `${b}/`);

function real(p) {
	try {
		return realpathSync.native(p);
	} catch {
		return p;
	}
}

// How long the never-reached roots, links followed, are reused: a walk of 70,000 folders resolves them once a second,
// not once per folder.
const ROOTS_REUSE_MS = 1000;
let rootsMemo = null;

/** The never-reached roots of `opts`, each as its name and its compared paths (as given and with links followed). */
function reachedRoots(opts) {
	const id = JSON.stringify([opts.home ?? homedir(), (opts.env ?? process.env).CLAUDE_CONFIG_DIR ?? null]);
	const now = Date.now();
	if (rootsMemo?.id === id && now - rootsMemo.at < ROOTS_REUSE_MS) return rootsMemo.roots;
	const roots = neverReachedRoots(opts).map(([name, root]) => [name, [...new Set([root, real(root)].map(key))]]);
	rootsMemo = { id, at: now, roots };
	return roots;
}

/**
 * The never-reached folder `path` is in, equals or holds, as `{ name, holds }` (`holds`: path only holds it), or null.
 * Links are followed; `opts.real` is the path already resolved, when the caller has it.
 */
function neverReachedAt(path, opts = {}) {
	const paths = [...new Set([path, opts.real ?? real(path)].map(key))];
	if (paths.some((p) => TRASH.test(p))) return { name: "the Trash", holds: false };
	for (const [name, roots] of reachedRoots(opts)) {
		if (paths.some((p) => roots.some((r) => inOrEqual(p, r)))) return { name, holds: false };
		if (paths.some((p) => roots.some((r) => inOrEqual(r, p)))) return { name, holds: true };
	}
	return null;
}

/** The name of the never-reached folder `path` is in or holds, or null. Links are followed. */
export function neverReached(path, opts = {}) {
	return neverReachedAt(path, opts)?.name ?? null;
}

/** Why no rule reaches `path`: it is in one, or it only holds one, which the text names. Null when it is reachable. */
export function neverWhy(path, opts = {}) {
	const at = neverReachedAt(path, opts);
	if (!at) return null;
	return at.holds ? `it holds ${at.name}, which no rule reaches` : `no rule reaches ${at.name}`;
}

// ── the protected list ──────────────────────────────────────────────────────

const esc = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** The shipped protected list. */
export const DEFAULT_PROTECTED = Object.freeze(JSON.parse(readFileSync(new URL("./facts.json", import.meta.url), "utf8")).protected.map((e) => Object.freeze(e)));

/**
 * The user's `protected` part of rules.json as list entries: `{ entries, refused: [why] }`. Each entry is an app name;
 * anything else is refused and named, and the rest hold.
 */
export function userProtected(value) {
	if (value === undefined) return { entries: [], refused: [] };
	if (!Array.isArray(value)) return { entries: [], refused: ["protected is not a list of app names"] };
	const entries = [];
	const refused = [];
	value.forEach((v, i) => {
		const text = typeof v === "string" ? v.trim() : "";
		if (text === "~" || text.startsWith("/") || text.startsWith("~/")) {
			const path = (text.startsWith("~") ? join(homedir(), text.slice(1)) : text).replace(/(?<=.)\/+$/, "");
			entries.push({ name: path, about: "a folder the user added", path });
		} else if (text) entries.push({ name: text, about: "an app the user added", app: text });
		else refused.push(`protected entry ${i + 1} is not an app name`);
	});
	return { entries, refused };
}

/**
 * The protected folder that `path` is, is inside, or holds, or null: the list's `path` entries, compared as the
 * never-reached folders are (no case, links followed).
 */
export function protectedFolder(path, list) {
	const entries = Array.isArray(list) ? list.filter((e) => typeof e?.path === "string") : [];
	if (!entries.length) return null;
	const paths = [...new Set([path, real(path)].map(key))];
	const covers = (e) => [...new Set([e.path, real(e.path)].map(key))].some((r) => paths.some((p) => inOrEqual(p, r) || inOrEqual(r, p)));
	return entries.find(covers)?.name ?? null;
}

const HEADLESS = /\s--headless(?:=|\s|$)/;
const compiled = new WeakMap();

function matcher(entry, home) {
	const cache = compiled.get(entry);
	if (cache?.home === home) return cache.test;
	let test;
	if (typeof entry.path === "string") {
		test = (cmd) => cmd.includes(entry.path);
	} else if (entry.app === "*") {
		const apps = new RegExp(`^(?:/System|${esc(home)})?/Applications/(?:[^/]+/)*?[^/]+\\.app/Contents/`);
		test = (cmd) => apps.test(cmd) && !HEADLESS.test(cmd);
	} else if (typeof entry.app === "string") {
		const bundle = new RegExp(`^/(?:[^/]+/)*?${esc(entry.app)}\\.app/Contents/`, "i");
		const program = new RegExp(`^(?:\\S*/)?${esc(entry.app)}(?:\\s|$)`, "i");
		test = (cmd) => bundle.test(cmd) || program.test(cmd);
	} else if (typeof entry.program === "string") {
		const re = new RegExp(entry.program);
		test = (cmd) =>
			splitExe(cmd)
				.slice(0, 2)
				.filter((t, i) => i === 0 || !t.startsWith("-"))
				.some((t) => re.test(t));
	} else {
		const re = new RegExp(entry.command);
		test = (cmd) => re.test(cmd);
	}
	compiled.set(entry, { home, test });
	return test;
}

/**
 * The name of the list entry that protects process `proc`, or null. `procs` is the process list, read for the
 * processes above it (an entry with `tree`).
 */
export function protectedBy(proc, procs = [], list = DEFAULT_PROTECTED, { home = homedir() } = {}) {
	if (typeof proc?.command !== "string") return null;
	const hit = (p, entries) => entries.find((e) => typeof p.command === "string" && matcher(e, home)(p.command))?.name ?? null;
	const own = hit(proc, list);
	if (own) return own;
	const trees = list.filter((e) => e.tree);
	if (!trees.length || !Array.isArray(procs)) return null;
	const byPid = pidMap(procs);
	const seen = new Set([proc.pid]);
	for (let cur = byPid.get(proc.ppid); cur && cur.pid > 1 && !seen.has(cur.pid); cur = byPid.get(cur.ppid)) {
		seen.add(cur.pid);
		const name = hit(cur, trees);
		if (name) return name;
	}
	return null;
}
