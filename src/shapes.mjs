/**
 * src/shapes.mjs — what the process rules (src/rules/) share: the shape of a command line, the root of a matched
 * tree, how long something stayed quiet across process lists, and the ports a candidate listens on. Nothing here
 * names a product; a rule describes its kind by shape.
 */

import { basename } from "node:path";
import { splitExe } from "./names.mjs";
import { platform } from "./platform/index.mjs";

/** The program's own name: the last path part of the command's first word. */
export const programOf = (command) => basename(splitExe(String(command ?? ""))[0] ?? "");

/** A program that runs a script it is handed (node, python, ...): the script, not the host, is the shape. */
export const isScriptHost = (command) => /^(?:node|bun|deno|python[\d.]*|ruby)$/.test(programOf(command));

/** The key of one process: its id and start time, so a reused id is a new process. */
export const procKey = (p) => `${p.pid}@${p.startKey ?? p.started}`;

/** The processes in `found` whose parent is not also in `found`: the root of each matched tree. */
export function roots(found) {
	const pids = new Set(found.map((p) => p.pid));
	return found.filter((p) => !pids.has(p.ppid));
}

/**
 * How long each thing stayed quiet, kept across process lists. `quiet(key, now, value, moved)` gives the
 * milliseconds since `key` was first seen or since `moved(lastValue, value)` last said it was active (each call
 * keeps `value` as the next call's last value, so activity is read between two lists, not summed); `sweep(keys)`
 * forgets what is no longer there. A restart of the engine counts as activity, so nothing goes as idle before its
 * mark has passed under one engine.
 */
export function createQuiet() {
	const last = new Map();
	return {
		quiet(key, now, value, moved = () => false) {
			const seen = last.get(key);
			const at = !seen || moved(seen.value, value) ? now : seen.at;
			last.set(key, { at, value });
			return now - at;
		},
		sweep(keys) {
			const live = new Set(keys);
			for (const k of last.keys()) if (!live.has(k)) last.delete(k);
		},
	};
}

/** How soon a copy must have been started for its owner to count as still launching them: the window the engine watches an ended program for. */
export const RELAUNCH_MS = 10 * 60_000;

/**
 * Gives the candidates of a rule, minus each one whose owner starts a new copy at once: a process that is not in its
 * tree, runs the same command line, was started in the last 10 minutes and has a live parent other than launchd. Ending the candidate only makes that owner start another, so it
 * stays; it goes in the pass after the owner has stopped launching copies.
 */
export function withoutRelaunched(candidates, processes, now = Date.now()) {
	if (!candidates.length) return candidates;
	const present = new Set(processes.map((p) => p.pid));
	const kids = new Map();
	for (const p of processes) kids.set(p.ppid, [...(kids.get(p.ppid) ?? []), p.pid]);
	const recent = processes.filter((p) => Number.isFinite(p.started) && now - p.started < RELAUNCH_MS && p.ppid > 1 && present.has(p.ppid));
	if (!recent.length) return candidates;
	return candidates.filter((c) => {
		const tree = new Set([c.pid]);
		for (const pid of tree) for (const k of kids.get(pid) ?? []) tree.add(k);
		return !recent.some((p) => !tree.has(p.pid) && p.command === c.command);
	});
}

/**
 * The TCP ports of process `pid` from one lsof call on it alone: `{ listening, connected }`, or null when lsof could
 * not be read. A name with `->` is a live connection; one without is a port it listens on.
 */
export async function tcpOf(pid, { execImpl } = {}) {
	const out = await platform.lsof(["-iTCP", "-F", "n"], { pids: [pid], timeout: 10_000, execImpl });
	if (out === null) return null;
	const names = [...platform.parseLsof(out).values()].flatMap((p) => p.files.map((f) => f.printed)).filter(Boolean);
	return { listening: names.filter((n) => !n.includes("->")).length, connected: names.filter((n) => n.includes("->")).length };
}

/**
 * The session a command belongs to, as a key: its scratch folder (`<scratchRoot>/<project>/<session>`), its shell
 * snapshot name, or its working-folder file. Null when the command names none.
 */
function sessionKey(command, scratchRoot) {
	if (typeof command !== "string") return null;
	if (scratchRoot) {
		const at = command.indexOf(`${scratchRoot}/`);
		if (at >= 0) {
			const parts = command.slice(at + scratchRoot.length + 1).split(/\s/)[0].split("/");
			if (parts.length >= 2 && parts[0] && parts[1]) return `scratch:${parts[0]}/${parts[1]}`;
		}
	}
	const snap = /\/\.claude\/shell-snapshots\/(snapshot-[\w.-]+?)\.sh/.exec(command);
	if (snap) return `snapshot:${snap[1]}`;
	const cwd = /\/(claude-[0-9a-f]{4,}-cwd)(?:\s|$)/.exec(command);
	return cwd ? `cwd:${cwd[1]}` : null;
}

/**
 * Gives the candidates of a rule's `found` processes (the root of each matched tree, or each match when `whole`),
 * minus each one while a live process outside its tree is tied to the same session: the session is not gone, and it
 * can start the program again. A process is live when the rule did not match it, or when it still has a live parent
 * (a matched one with no live parent is a leftover itself). Every rule that ends a program whose owner is its parent
 * runs its matches through this one check.
 */
export function withoutLiveSession(found, processes, scratchRoot, { whole = false } = {}) {
	if (!found.length) return found;
	const matched = new Set(found.map((p) => p.pid));
	const present = new Set(processes.map((p) => p.pid));
	const kids = new Map();
	for (const p of processes) kids.set(p.ppid, [...(kids.get(p.ppid) ?? []), p.pid]);
	const keyed = new Map();
	for (const p of processes) {
		const k = sessionKey(p.command, scratchRoot);
		if (!k) continue;
		const live = !matched.has(p.pid) || (p.ppid > 1 && present.has(p.ppid));
		if (live) keyed.set(k, [...(keyed.get(k) ?? []), p.pid]);
	}
	return (whole ? found : roots(found)).filter((c) => {
		const key = sessionKey(c.command, scratchRoot);
		if (!key) return true;
		const tree = new Set([c.pid]);
		for (const pid of tree) for (const k of kids.get(pid) ?? []) tree.add(k);
		return !(keyed.get(key) ?? []).some((pid) => !tree.has(pid));
	});
}
