/**
 * src/temp-makers.mjs — who made a folder in the temp folder, from a fact the Mac gives: the repositories the engine
 * already found (`rememberRepos`) name their temp folders in their own tests (`mkdtemp(join(tmpdir(), "name-"))`,
 * `mktemp -d /tmp/name-XXXX`), and a folder whose name starts with exactly one repository's name is that repository's.
 * A name two repositories use, or one no repository uses, gives nothing: the maker stays `unknown`. Read-only, and
 * the names stay on this Mac (the maker goes only to the act log).
 */

import { readFileSync, readdirSync, statSync } from "node:fs";
import { basename, join } from "node:path";

const TEST_DIRS = ["test", "tests", "spec", "scripts", "ops", "__tests__"];
const SOURCE_EXT = /\.(?:m?[jt]s|cjs|jsx?|tsx?|py|sh|rs|swift)$/;
const MAX_FILES = 400;
const MAX_BYTES = 256 * 1024;
const MIN_PREFIX = 4;
const TEMP_LINE = /mkdtemp|tmpdir|TemporaryDirectory|mktemp|NamedTemporaryFile|tempfile/;
const PREFIX_SHELL = /mktemp\b[^\n]*?\/([A-Za-z][A-Za-z0-9_.]*(?:-[A-Za-z0-9_.]+)*-)X{3,}/g;
const PREFIX_LITERAL = /["'`]([A-Za-z][A-Za-z0-9_.]*(?:-[A-Za-z0-9_.]+)*-)(?=["'`]|\$\{)/g;

/** The temp-folder name prefixes a text of source names (a folder name starting with one is that code's). */
export function prefixesIn(text) {
	const out = new Set();
	for (const line of String(text).split("\n")) {
		if (!TEMP_LINE.test(line)) continue;
		for (const re of [PREFIX_SHELL, PREFIX_LITERAL]) for (const m of line.matchAll(re)) if (m[1].length >= MIN_PREFIX) out.add(m[1]);
	}
	return out;
}

function sourceFiles(repo) {
	const files = [];
	const walk = (dir, depth) => {
		let names;
		try {
			names = readdirSync(dir);
		} catch {
			return;
		}
		for (const n of names) {
			if (files.length >= MAX_FILES) return;
			if (n === "node_modules" || n.startsWith(".")) continue;
			const p = join(dir, n);
			let st;
			try {
				st = statSync(p);
			} catch {
				continue;
			}
			if (st.isDirectory()) {
				if (depth < 2) walk(p, depth + 1);
			} else if (SOURCE_EXT.test(n) && st.size <= MAX_BYTES) files.push(p);
		}
	};
	for (const d of TEST_DIRS) walk(join(repo, d), 0);
	return files;
}

/** The prefixes of one repository: `Set<string>`. */
export function repoPrefixes(repo, read = (p) => readFileSync(p, "utf8")) {
	const out = new Set();
	for (const f of sourceFiles(repo)) {
		try {
			for (const p of prefixesIn(read(f))) out.add(p);
		} catch {
			// an unreadable file names nothing
		}
	}
	return out;
}

const repos = new Set();
let index = null;

/** Tells the index which repository folders exist on this Mac (the engine's own scan); a new one rebuilds it on the next ask. */
export function rememberRepos(paths) {
	for (const p of paths ?? []) if (typeof p === "string" && p && !repos.has(p)) (repos.add(p), (index = null));
}

/** Clears what was remembered (tests). */
export function forgetRepos() {
	repos.clear();
	index = null;
}

/** prefix -> the repository folders whose tests use it. */
export function buildIndex(list, prefixesOf = repoPrefixes) {
	const built = new Map();
	for (const repo of list) for (const p of prefixesOf(repo)) built.set(p, [...(built.get(p) ?? []), repo]);
	return built;
}

/**
 * The repository whose tests name a temp folder `name`: `{ name, path }` for the longest matching prefix when exactly
 * one repository holds it, else null. `given` is an index of `buildIndex` (default: the remembered repositories').
 */
export function tempMaker(name, given = null) {
	if (typeof name !== "string" || !name) return null;
	const map = given ?? (index ??= buildIndex([...repos]));
	let best = null;
	for (const p of map.keys()) if (name.startsWith(p) && (!best || p.length > best.length)) best = p;
	if (!best) return null;
	const owners = [...new Set(map.get(best).map((r) => basename(r)))];
	return owners.length === 1 ? { name: owners[0], path: map.get(best)[0] } : null;
}
