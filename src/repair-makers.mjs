/**
 * src/repair-makers.mjs — the one-time repair of old act lines. An act written before a maker rule existed holds
 * `unknown` as its app. At engine start this pass rereads the four act logs (engine.log, engine.log.1, rust.log and
 * rust.log.1), resolves the maker with `makerOf` for each done remove or end act whose app is unknown, and rewrites only
 * the unknown fields of that act's `maker` text: the act, its time and every other byte of the line stay as written. A
 * second run finds nothing to name and writes nothing, so it is safe to run twice.
 *
 * A file nobody holds open (`.1`) goes through a temp file and a rename. The two live logs are held open by the service
 * manager, and a rename would leave its writer on a file that is gone: they are written in place, from the temp file.
 */

import { readFileSync, renameSync, unlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { FIELDS, UNKNOWN, makerOf } from "./makers.mjs";

const LOGS = ["engine.log.1", "rust.log.1", "engine.log", "rust.log"];

/** The end of the `{...}` that starts at `from` (no nested object in a maker); -1 when it never closes. */
function objectEnd(text, from) {
	for (let i = text.indexOf("}", from); i !== -1; i = text.indexOf("}", i + 1)) {
		try {
			JSON.parse(text.slice(from, i + 1));
			return i + 1;
		} catch {}
	}
	return -1;
}

/** The line with its unknown maker fields named, or the same line when nothing changes. */
export function repairLine(line) {
	if (!line.includes('"app":"unknown"')) return line;
	let rec;
	try {
		rec = JSON.parse(line);
	} catch {
		return line;
	}
	const a = rec?.act;
	if (!a || typeof a !== "object" || !a.done || (a.act !== "remove" && a.act !== "end") || a.maker?.app !== UNKNOWN) return line;
	const isProc = a.subject === "process";
	const target = String(a.target ?? "");
	const item = isProc ? { subject: "process", command: target.replace(/^\d+\s*\((.*)\)$/s, "$1"), rule: a.rule } : { subject: "folder", path: target, rule: a.rule };
	const fresh = makerOf(item, { source: () => UNKNOWN });
	if (fresh.app === UNKNOWN) return line;
	const at = line.indexOf('"maker":{');
	if (at === -1) return line;
	const from = at + '"maker":'.length;
	const end = objectEnd(line, from);
	if (end === -1) return line;
	let text = line.slice(from, end);
	for (const f of FIELDS) {
		if (a.maker[f] === UNKNOWN && fresh[f] !== UNKNOWN) text = text.replace(`"${f}":"unknown"`, `"${f}":${JSON.stringify(fresh[f])}`);
	}
	return line.slice(0, from) + text + line.slice(end);
}

/** The text of a log with each repairable act line named. Every other byte is kept, a line break included. */
export function repairText(text) {
	return text.replace(/[^\n]+/g, repairLine);
}

/** Repairs the four logs of `dir`. Gives how many files changed. */
export function repairMakers(dir) {
	let changed = 0;
	for (const name of LOGS) {
		const file = join(dir, name);
		try {
			const before = readFileSync(file, "utf8");
			const after = repairText(before);
			if (after === before) continue;
			const tmp = `${file}.repair.tmp`;
			writeFileSync(tmp, after);
			if (name.endsWith(".1")) renameSync(tmp, file);
			else {
				writeFileSync(file, readFileSync(tmp));
				unlinkSync(tmp);
			}
			changed++;
		} catch {}
	}
	return changed;
}
