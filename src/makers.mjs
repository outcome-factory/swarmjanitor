/**
 * src/makers.mjs — who made an item the engine clears or keeps: the app, the company that makes the app, its type, its
 * source repository, its agent and its session. Taken only from what the engine already reads: the item's path or
 * command and its rule, the owner reader that named its session (the judge's verdict), and the folder's git remote.
 * Nothing is guessed: a field nothing shows is `unknown`.
 *
 * The list of known makers is the data file src/makers.json (public apps only), so a new maker is one line there. The
 * source and the session are read on this Mac and written only to this Mac's own log: `countable()` is what metrics
 * may see (a yes or no for the app, never a name, a path, a source or a session).
 */

import { lstatSync, readFileSync } from "node:fs";
import { basename, dirname, join, sep } from "node:path";
import { ruleFacts } from "./facts.mjs";
import { tempMaker } from "./temp-makers.mjs";

export const UNKNOWN = "unknown";
export const TYPES = ["test folder", "work folder", "session scratch", "package cache", "browser copy", "process"];
export const FIELDS = ["app", "company", "type", "source", "agent", "session"];

const DATA = JSON.parse(readFileSync(new URL("./makers.json", import.meta.url), "utf8"));
const APPS = DATA.apps.map((e) => ({ ...e, re: e.match ? new RegExp(e.match, "i") : null }));
export const MAKER_TYPES = Object.freeze({ ...DATA.types });
const MAKER_READERS = Object.freeze({ ...DATA.readers });

/** The remote of the git checkout at `path` as `host/owner/name`, without any sign-in part; `unknown` when none. */
export function gitSource(path, read = (p) => readFileSync(p, "utf8")) {
	try {
		let dot = join(path, ".git");
		let config;
		const st = lstatSync(dot);
		if (st.isDirectory()) config = join(dot, "config");
		else {
			// A linked worktree: `.git` names its folder, whose `commondir` holds the shared config.
			const gitdir = /^gitdir:\s*(.+)$/m.exec(read(dot))?.[1]?.trim();
			if (!gitdir) return UNKNOWN;
			let common = gitdir;
			try {
				common = join(gitdir, read(join(gitdir, "commondir")).trim());
			} catch {}
			config = join(common, "config");
			dot = gitdir;
		}
		const url = /\[remote "origin"\][^[]*?\burl\s*=\s*(\S+)/.exec(read(config))?.[1];
		if (!url) return UNKNOWN;
		const m = /^(?:[a-z+]+:\/\/)?(?:[^@/]*@)?([^/:]+)[:/](.+?)(?:\.git)?\/?$/i.exec(url);
		return m ? `${m[1]}/${m[2]}` : UNKNOWN;
	} catch {
		return UNKNOWN;
	}
}

/** The rules whose folder name is the session itself (rule ids from the rules' own facts, never a second list). */
const NAMED_BY_FOLDER = new Set(["worktrees", "session-scratch"].map((n) => ruleFacts(n).name));
/** The rules whose folders only a board makes: its run or ticket folder name is the run, which is the session. */
const BOARD_RULES = new Set(["finished-board-runs", "listed-run-folders", "closed-ticket-folders"].map((n) => ruleFacts(n).name));

/** The kinds that no owner reader names: a tool of no known kind made them, so agent and session read "other tool" (one row for each kind, not for each folder). */
/** The rules whose folders a test run leaves in the temp folder. */
const TEMP_MAKER_RULES = new Set(["test-folders", "dead-test-runs", "temp-entries", "private-tmp-folders", "temp-clones"]);

const OTHER_TOOL = "other tool";
const UNNAMED_KINDS = new Set(["no-rule-folder", "uv-cache-entries", "temp-clones", "private-tmp-folders", "temp-entries"]);

/** The kinds no one agent owns by nature (a shared browser copy, a package or build cache): agent and session read "shared", so only a real unknown stays in the unknown share. */
const SHARED = "shared";
const SHARED_KINDS = new Set(["chrome-copies", "playwright-browsers", "rebuildable-folders", "dev-caches", "module-caches", "idle-node-modules"]);

const underRoot = (path, roots) => typeof path === "string" && (roots ?? []).some((r) => typeof r === "string" && r && path.startsWith(r.endsWith(sep) ? r : r + sep));

const readerOf = (agent) => (typeof agent === "string" ? agent.replace(/ \d+$/, "") : null);

/**
 * The maker of one item: `{ app, company, type, source, agent, session }`. `item` is `{ subject, path, command, rule,
 * agent, session }`: `agent` and `session` are what the judge's verdict carries (the owner reader that named the
 * session, and its id). `source` reads the folder's git remote (injectable for tests).
 */
export function makerOf({ subject = "folder", path, command, rule, agent, session, boardRoots } = {}, { source = gitSource, tempIndex = null } = {}) {
	const subjectIsProcess = subject === "process";
	const type = subjectIsProcess ? "process" : (MAKER_TYPES[rule] ?? UNKNOWN);
	const text = (subjectIsProcess ? command : path) ?? "";
	const hit = (e) => (e.rule && e.rule === rule) || (e.re && e.re.test(text));
	const found = APPS.find((e) => !e.fallback && hit(e));
	const reader = MAKER_READERS[readerOf(agent)];
	const isFolder = !subjectIsProcess && typeof path === "string";
	// With no owner reader, a folder a board made names its run: agent board, session the folder name.
	const byBoard = isFolder && !reader && (BOARD_RULES.has(rule) || underRoot(path, boardRoots));
	const named = isFolder && (byBoard || NAMED_BY_FOLDER.has(rule)) ? basename(path) : null;
	const listed = found ?? (reader && reader.app !== UNKNOWN ? reader : null) ?? APPS.find((e) => e.fallback && hit(e)) ?? null;
	// A test or temp folder no list entry names: the one repository whose own tests use its name made it.
	const byTests = !listed && isFolder && TEMP_MAKER_RULES.has(rule) ? tempMaker(basename(path), tempIndex) : null;
	const from = listed ?? (byTests ? { app: byTests.name, company: UNKNOWN } : null);
	return {
		app: from?.app ?? UNKNOWN,
		company: from?.company ?? UNKNOWN,
		type,
		source: !subjectIsProcess && typeof path === "string" ? source(path) : UNKNOWN,
		agent: reader?.agent ?? (readerOf(agent) || (byBoard ? "board" : agentByFolder(rule, isFolder ? path : null))),
		session: typeof session === "string" && session ? session : (named ?? (isFolder && UNNAMED_KINDS.has(rule) ? OTHER_TOOL : isFolder && SHARED_KINDS.has(rule) ? SHARED : UNKNOWN)),
	};
}

/**
 * The agent of a folder no owner reader named, from its rule and path: a session-scratch folder lives in the agent's own
 * temp folder (`claude-<uid>/<project>/<session id>`), a worktree under `.claude/worktrees` is the desktop app's, one
 * under a board's run folders is the board's, and any other worktree is a manual one. UNKNOWN for every other rule.
 */
function agentByFolder(rule, path) {
	if (typeof path !== "string") return UNKNOWN;
	if (rule === "session-scratch") return "claude";
	if (UNNAMED_KINDS.has(rule)) return OTHER_TOOL;
	if (SHARED_KINDS.has(rule)) return SHARED;
	if (rule !== "worktrees") return UNKNOWN;
	if (path.includes(`${sep}.claude${sep}worktrees${sep}`)) return "desktop";
	return /[/\\]\.outcome-factory[/\\]/.test(path) ? "board" : "manual";
}

/** What metrics may see of a maker: only whether the app is known. */
export const countable = (maker) => ({ known: Boolean(maker) && maker.app !== UNKNOWN });

/** The share of `records` (act lines of removals) by freed bytes whose app is unknown, 0 to 1; null with nothing freed. */
export function unknownShare(records) {
	let all = 0;
	let unknown = 0;
	for (const r of records) {
		const b = r?.freedBytes;
		if (!Number.isFinite(b) || b <= 0) continue;
		all += b;
		if (!r.maker || r.maker.app === UNKNOWN) unknown += b;
	}
	return all ? unknown / all : null;
}
