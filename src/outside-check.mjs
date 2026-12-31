// `node ops/outside-check.mjs [--dir <settings folder>] [--hours 6|24|168|720]`: measures the scorecard numbers for the Rust engine
// from outside Swarm Janitor and writes one line for each to results.jsonl:
// `{"at","check":"outside","engine":"rust","case":"<number>","ok":<true when the Rust value agrees with the outside value>,"reason","node","rust","outside"}`.
//
// Three values for each number, over the same hours:
//   node     the app's scorecard over the Node engine's log alone;
//   rust     the app's scorecard over the Rust engine's log alone (what the app shows once Rust cleans);
//   outside  a reading that shares no code with the app or the score check: the raw log lines, then the machine itself
//            (does the removed folder exist again, does the ended program's id run again under its name, what does
//            `ps` say of the engine's memory and CPU).
// A number that is empty is false, with the side that is empty named in `reason`.
import { execFileSync } from "node:child_process";
import { existsSync, lstatSync, mkdtempSync, readFileSync, rmSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createApi } from "./api.mjs";
import { appendResult } from "./results.mjs";
import { platform } from "./platform/index.mjs";
import { FIELD } from "./score-check.mjs";

const HOUR = 3_600_000;
const MIN = 60_000;
const OUTSIDE_CASES = ["right", "wrong", "missed", "left-alone", "disk-freed", "memory-used", "processor-used", "memory-cleared", "programs-stopped"];
const WINDOW = { 6: "6h", 24: "1d", 168: "1w", 720: "1mo" };

/** The lines of one log file, rolled file first; a line that is not JSON is left out. */
function rawLines(dir, name) {
	const lines = [];
	for (const f of [`${name}.1`, name]) {
		let text = "";
		try {
			text = readFileSync(join(dir, f), "utf8");
		} catch {
			continue;
		}
		for (const l of text.split("\n")) {
			try {
				lines.push(JSON.parse(l));
			} catch {
				/* not a line of the log */
			}
		}
	}
	return lines;
}

/** The machine as `ps` and the file system show it. Injected in tests. */
function systemProbes() {
	return {
		pathExists: (p) => {
			try {
				lstatSync(p);
				return true;
			} catch {
				return false;
			}
		},
		/** The names of all running programs, by id (the last part of the command). */
		programs: () => {
			const out = execFileSync("ps", ["-axo", "pid=,comm="], { encoding: "utf8", maxBuffer: 64 << 20 });
			return new Map(out.split("\n").flatMap((l) => {
				const m = /^\s*(\d+)\s+(.*)$/.exec(l);
				return m ? [[Number(m[1]), m[2].split("/").pop()]] : [];
			}));
		},
		/** The memory footprint in megabytes (what the system's `footprint` reports, the number the Rust budget is in), CPU seconds and run seconds of one program, or null when it does not run. */
		usage: (pid) => {
			try {
				const out = execFileSync("ps", ["-o", "rss=,cputime=,etime=", "-p", String(pid)], { encoding: "utf8" }).trim();
				const [rss, cpu, up] = out.split(/\s+/);
				let mb = Number(rss) / 1024;
				try {
					const m = /phys_footprint:\s*([\d.]+)\s*(KB|MB|GB)/.exec(execFileSync("footprint", ["-p", String(pid)], { encoding: "utf8" }));
					if (m) mb = Number(m[1]) * { KB: 1 / 1024, MB: 1, GB: 1024 }[m[2]];
				} catch {
					/* no footprint tool: the resident size stands */
				}
				return { rssMb: mb, cpuSec: seconds(cpu), upSec: seconds(up) };
			} catch {
				return null;
			}
		},
		/** The id of the Rust engine: the program that holds its lock file open, else null. */
		enginePid: async (dir) => {
			const out = await platform.lsof(["-t", join(dir, "rust.lock")]);
			const pid = Number(String(out ?? "").split("\n")[0]);
			return pid > 0 ? pid : null;
		},
	};
}

/** `[[dd-]hh:]mm:ss(.ss)` as seconds. */
export function seconds(text) {
	const m = /^(?:(\d+)-)?(?:(\d+):)?(\d+):(\d+(?:\.\d+)?)$/.exec(String(text ?? ""));
	return m ? Number(m[1] ?? 0) * 86400 + Number(m[2] ?? 0) * 3600 + Number(m[3]) * 60 + Number(m[4]) : null;
}

/** The scorecard of the app over the given log files of `dir` only (the files are linked into a scratch folder). */
function scorecardOf(dir, files, now, window) {
	const scratch = mkdtempSync(join(tmpdir(), "outside-"));
	try {
		for (const f of files) if (existsSync(join(dir, f))) symlinkSync(join(dir, f), join(scratch, f));
		const api = createApi({ dir: scratch, state: () => ({}), now: () => now });
		return api.answer("/v1/scorecard", new URLSearchParams()).body.windows.find((w) => w.window === window).numbers;
	} finally {
		rmSync(scratch, { recursive: true, force: true });
	}
}

/** The outside reading of each number, from the raw Rust log and the machine. */
async function outsideNumbers({ dir, from, to, probes }) {
	const raw = rawLines(dir, "rust.log").filter((l) => l.act && typeof l.act === "object" && l.act.done && (l.act.act === "remove" || l.act.act === "end"));
	const inWindow = raw.filter((l) => Date.parse(l.at) >= from && Date.parse(l.at) < to);
	const acts = inWindow.map((l) => ({ ...l.act, t: Date.parse(l.at), n: raw.indexOf(l) }));
	const removes = acts.filter((a) => a.act === "remove");
	const ends = new Map();
	for (const a of acts.filter((x) => x.act === "end")) ends.set(a.target, a);
	const running = probes.programs();
	const nameOf = (a) => String(a.target).replace(/^\d+\s*\((.*)\)$/, "$1");
	// Every end in the log, for the rule "the same program ended again within a day".
	const laterEnds = raw.map((l, n) => ({ ...l.act, t: Date.parse(l.at), n })).filter((a) => a.act === "end");
	// A program is back when its id runs again under its own name, or the same rule ended a program of that name again within a day.
	const back = (a) => {
		return idRuns(a) || laterEnds.some((b) => b.rule === a.rule && nameOf(b) === nameOf(a) && b.n > a.n && b.t - a.t <= 24 * HOUR);
	};
	const goneFolders = removes.filter((a) => !probes.pathExists(a.target));
	const idRuns = (a) => {
		const m = /^(\d+) \((.*)\)$/.exec(String(a.target));
		return m ? running.get(Number(m[1])) === m[2].slice(0, 15) || running.get(Number(m[1])) === m[2] : false;
	};
	// Stopped is a fact of the machine (the id does not run); stayed gone also asks that no program of that rule and name was ended again.
	const stopped = [...ends.values()].filter((a) => !idRuns(a));
	const goneEnds = [...ends.values()].filter((a) => !back(a));
	const total = removes.length + ends.size;
	const right = goneFolders.length + goneEnds.length;
	const sum = (xs) => xs.reduce((n, x) => n + (Number.isFinite(x) ? x : 0), 0);
	const status = readJsonFile(join(dir, "status.json"));
	const listed = (status?.rows ?? []).flatMap((r) => r.clearable ?? []);
	const walked = Date.parse(status?.at) >= from && Date.parse(status?.at) <= to;
	const pid = await probes.enginePid(dir);
	const use = pid ? probes.usage(pid) : null;
	return {
		right,
		wrong: total - right,
		// The walk lists at most a part of its clearable folders: the ones still on disk are a floor, not the number.
		missed: walked && listed.length ? listed.filter((p) => probes.pathExists(p)).length : null,
		// Sizing every left-alone folder from outside takes `du` over tens of thousands of folders: not run here.
		"left-alone": null,
		"disk-freed": sum(goneFolders.map((a) => a.freedBytes)),
		"memory-used": use ? Math.round(use.rssMb) : null,
		"processor-used": use?.upSec ? Math.round((use.cpuSec / use.upSec) * 10_000) / 100 : null,
		"memory-cleared": sum(goneEnds.map((a) => a.freedMb)),
		"programs-stopped": stopped.length,
	};
}

const readJsonFile = (f) => {
	try {
		return JSON.parse(readFileSync(f, "utf8"));
	} catch {
		return null;
	}
};

const empty = (x) => x === null || x === undefined;
// A count or a sum must match exactly. Memory and processor are readings of a moving program: the app's number is the
// highest line or the mean of lines over the window, the outside one a single `ps` reading, so they agree within a band.
const BAND = { "memory-used": { abs: 2, rel: 0.25 }, "processor-used": { abs: 0.5, rel: 0.5 } };
const same = (a, b, c) => {
	if (empty(a) || empty(b)) return false;
	const band = BAND[c];
	return Math.abs(a - b) <= (band ? Math.max(band.abs, band.rel * Math.abs(b)) : 1e-6 * Math.max(1, Math.abs(b)));
};

/** Why a line is true or false: `same`, or which side is empty, or the three values. */
export function outsideReason(rust, outside, node, ok) {
	if (ok) return "same";
	if (empty(rust) && empty(outside)) return "both empty";
	if (empty(rust)) return "rust empty";
	if (empty(outside)) return "outside empty";
	return `differ rust=${rust} outside=${outside} node=${node ?? "empty"}`;
}

/**
 * Measures the nine numbers for the last `hours` and adds one `outside` line for each. Gives `{ lines, node, rust, outside }`.
 * `write: false` measures without adding lines.
 */
export async function outsideCheck({ dir, hours = 24, now = Date.now(), probes = systemProbes(), write = true }) {
	const window = WINDOW[hours];
	if (!window) throw new Error("--hours is 6, 24, 168 or 720");
	const to = Math.floor(now / MIN) * MIN;
	const node = scorecardOf(dir, ["engine.log", "engine.log.1", "status.json"], to, window);
	const rust = scorecardOf(dir, ["rust.log", "rust.log.1", "status.json"], to, window);
	const outside = await outsideNumbers({ dir, from: to - hours * HOUR, to, probes });
	const lines = OUTSIDE_CASES.map((c) => {
		const r = rust[FIELD[c]];
		const o = outside[c];
		const ok = same(r, o, c);
		return { check: "outside", engine: "rust", case: c, ok, reason: outsideReason(r, o, node[FIELD[c]], ok), node: node[FIELD[c]] ?? null, rust: r ?? null, outside: o ?? null };
	});
	if (write) for (const line of lines) appendResult(dir, line, { now: () => now });
	return { lines, node, rust, outside };
}
