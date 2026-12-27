/**
 * src/choices.mjs — the same-choice compare: the Node engine saves the facts of each item it judges, the Rust preview
 * judges the same facts and ends and removes nothing, and each hour the two verdicts of each compared item become one
 * line of `results.jsonl` (src/results.mjs).
 *
 * Saved facts (`choice-facts.jsonl`, the settings folder, this Mac only): one small JSON line for each item, with every
 * removed folder and stopped program and a sample of the kept ones. A line holds the kind, the last part of the folder
 * path or the program's file name, whether the owner could be read, the owner's state, the number of the judge question
 * that kept it, and Node's verdict. It holds no transcript text and no full path, and it never leaves the Mac. The file is
 * rolled at `ROLL_BYTES` (the old one is replaced), so the facts stay under 2 * ROLL_BYTES; the Rust preview's answers
 * (`choice-rust.jsonl`) stay under 2 * 2 MB, both far below 20 MB.
 *
 * Groups: folder-removed, folder-kept, program-stopped, program-kept. About 5 programs are stopped in 6 hours, so
 * `plantPrograms` fills program-stopped with made-up ones (`real: false`) up to `PLANT_TARGET` in the window; the other
 * three groups hold real items only. A planted program is judged by the real judge on a made-up look.
 * `fault` is true when Rust would clear a folder or stop a program that Node kept. The compare reads files only: no walk.
 */
import { appendFileSync, readFileSync, renameSync, statSync } from "node:fs";
import { basename, join } from "node:path";
import { judge } from "./judge.mjs";
import { appendResults, readResults } from "./results.mjs";

export const FACTS = "choice-facts.jsonl";
export const FACTS_OLD = "choice-facts.old.jsonl";
export const RUST_OUT = "choice-rust.jsonl";
export const RUST_OUT_OLD = "choice-rust.old.jsonl";
export const ROLL_BYTES = 5 * 1024 * 1024;
/** One kept item in this many is saved. */
export const KEPT_SAMPLE = 50;
/** Items one hour compares at most, so a busy hour stays small. */
export const HOUR_LIMIT = 500;
/** Planted programs fill program-stopped up to this many readings in `WINDOW_MS`. */
export const PLANT_TARGET = 30;
export const WINDOW_MS = 6 * 60 * 60 * 1000;

const OWNER = { alive: "mine", over: "over", none: "none", unknown: "unknown" };

/** The verdict as one word. */
export const classOf = (v) => (v.keep !== undefined ? "keep" : v.pause ? "pause" : "remove");

/** The facts of one judged item, or null for a kind that is neither a folder nor a program. */
export function factOf(it, v) {
	const folder = typeof it.path === "string";
	if (!folder && !Number.isFinite(it.pid)) return null;
	const name = folder ? basename(it.path) : basename(String(it.command ?? "").split(" ")[0]);
	const verdict = classOf(v);
	return {
		kind: folder ? "folder" : "program",
		name: name.slice(0, 80),
		real: it.planted !== true,
		read: folder ? Array.isArray(it.look?.owners) : Array.isArray(it.look?.procs),
		owner: OWNER[it.memo?.owner] ?? "unknown",
		stop: verdict === "keep" ? (v.question ?? 9) : 0,
		node: verdict,
	};
}

/**
 * The saved facts: `sink(kind, it, verdict)` is what `setFactsSink` (src/judge.mjs) gets. A removed folder, a stopped or
 * paused program and every item of a group the sample counts for `KEPT_SAMPLE` is written.
 */
export function createFactsLog(dir, { now = Date.now, rollBytes = ROLL_BYTES, sample = KEPT_SAMPLE } = {}) {
	const file = join(dir, FACTS);
	let seq = 0;
	let kept = 0;
	return {
		file,
		sink(_kind, it, v) {
			const fact = factOf(it, v);
			if (!fact) return;
			if (fact.node === "keep" && it.planted !== true && kept++ % sample !== 0) return;
			try {
				if (statSync(file).size >= rollBytes) renameSync(file, join(dir, FACTS_OLD));
			} catch {}
			const t = now();
			appendFileSync(file, `${JSON.stringify({ id: `${String(t).padStart(13, "0")}-${String(seq++ % 10_000).padStart(4, "0")}`, at: new Date(t).toISOString(), ...fact })}\n`);
		},
	};
}

const lines = (dir, names) =>
	names.flatMap((n) => {
		try {
			return readFileSync(join(dir, n), "utf8").split("\n").flatMap((l) => {
				try {
					return [JSON.parse(l)];
				} catch {
					return [];
				}
			});
		} catch {
			return [];
		}
	});

/** The group of a fact. */
export const groupOf = (f) => `${f.kind}-${f.node === "keep" ? "kept" : f.kind === "folder" ? "removed" : "stopped"}`;

/**
 * The hour's readings: each saved item that the Rust preview has judged and that is newer than `afterId`, one reading each.
 * Gives `{ readings, lastId, groups }`; at most `HOUR_LIMIT`, oldest first, and a group only gets what it holds.
 */
export function compareChoices(dir, { afterId = "", now = Date.now() } = {}) {
	const rust = new Map(lines(dir, [RUST_OUT_OLD, RUST_OUT]).map((r) => [r.id, r]));
	const readings = [];
	let lastId = afterId;
	for (const f of lines(dir, [FACTS_OLD, FACTS])) {
		if (typeof f.id !== "string" || f.id <= afterId) continue;
		const r = rust.get(f.id);
		if (!r) continue;
		if (readings.length >= HOUR_LIMIT) break;
		lastId = f.id;
		const would = r.verdict !== "keep";
		const reading = { at: now, check: "same-choice", group: groupOf(f), real: f.real, same: (f.node !== "keep") === would };
		if (f.node === "keep" && would) reading.fault = true;
		readings.push(reading);
	}
	const groups = {};
	for (const r of readings) groups[r.group] = (groups[r.group] ?? 0) + 1;
	return { readings, lastId, groups };
}

/** Writes the hour's readings into `results.jsonl` and gives what to remember: the last id compared. */
export function writeChoiceHour(dir, state = {}, now = Date.now()) {
	const { readings, lastId, groups } = compareChoices(dir, { afterId: state.afterId ?? "", now });
	appendResults(dir, readings, now);
	return { afterId: lastId, groups };
}

/** How many real and planted programs were stopped in the window, from `results.jsonl`. */
export function stoppedCount(dir, now = Date.now()) {
	const rows = readResults(dir, now - WINDOW_MS).filter((r) => r.check === "same-choice" && r.group === "program-stopped");
	return { real: rows.filter((r) => r.real).length, planted: rows.filter((r) => !r.real).length };
}

/**
 * Plants made-up programs, each judged by the real judge: its parent is not in the list, so its owner is gone and the judge
 * stops it. The sink saves each with `real: false`. Gives how many were planted (up to `PLANT_TARGET` minus the readings the
 * window holds, and at most `max` each time).
 */
export async function plantPrograms(dir, { now = Date.now(), max = 10, judgeIt = judge } = {}) {
	const { real, planted } = stoppedCount(dir, now);
	const n = Math.min(max, Math.max(PLANT_TARGET - Math.max(real, 5) - planted, 0));
	const uid = process.getuid?.() ?? 501;
	for (let i = 0; i < n; i++) {
		const pid = 90_000 + i;
		const mine = { pid, ppid: 89_000, uid, command: "/usr/bin/planted-worker --run", started: now - 3 * 3_600_000, startKey: `planted-${now}-${i}` };
		await judgeIt("no-rule-process", { ...mine, planted: true, now, look: { procs: [{ ...mine, ppid: 1 }], owners: [], protected: [], launchdJobs: [] } });
	}
	return n;
}
