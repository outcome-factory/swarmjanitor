// `node ops/outside-check.mjs [--dir <settings folder>] [--hours 6|24|168|720]`: measures the 11 scorecard numbers for the Rust engine
// from outside Swarm Janitor and writes one line for each to results.jsonl:
// `{"at","check":"outside","engine":"rust","case":"<number>","ok":<true when the Rust value agrees with the outside value>,"reason","node","rust","outside"}`.
//
// Three values for each number, over the same hours:
//   node     the app's scorecard over the Node engine's log alone;
//   rust     the app's scorecard over the Rust engine's log alone (what the app shows once Rust cleans);
//   outside  a reading that shares no code with the app or the score check: the raw log lines, then the machine itself
//            (does the removed folder exist again, does the ended program's id run again under its name, what does
//            `ps` say of the engine's memory and CPU).
// memory-used is the engine's physical footprint (the self line's rssMb); processor-used is its share of one core over a
// one-minute window of two CPU-time readings (the self line's cpuPct), never the resident size or the lifetime mean.
// A number that is empty is false, with the side that is empty named in `reason`.
import { execFileSync } from "node:child_process";
import { existsSync, lstatSync, mkdtempSync, readFileSync, rmSync, symlinkSync } from "node:fs";
import { writeJson } from "./state-file.mjs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createApi } from "./api.mjs";
import { appendResult } from "./results.mjs";
import { leftAlone } from "./left-alone.mjs";
import { platform } from "./platform/index.mjs";
import { FIELD } from "./score-check.mjs";

const HOUR = 3_600_000;
const MIN = 60_000;
const OUTSIDE_CASES = ["right", "wrong", "missed", "left-alone", "disk-freed", "memory-used", "processor-used", "memory-cleared", "programs-stopped", "processor-recovered", "hot-times"];
// The self line states its CPU share over about a minute; the outside reading covers the same span.
const SELF_WINDOW_MS = 60_000;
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
		/**
		 * One program, read the way the engine's self line reads itself: `footprintMb` is the physical footprint (the system's
		 * `footprint`; the resident size only when that tool is missing), and `windowCpuSec` over `windowSec` is the CPU time the
		 * program used between two readings a window apart (the self line's `cpuPct` is the same share over its own gap), not its
		 * lifetime mean. `rssMb`, `cpuSec` and `upSec` are the single `ps` readings. Null when the program does not run.
		 */
		usage: async (pid, windowMs = SELF_WINDOW_MS) => {
			const ps = () => {
				const out = execFileSync("ps", ["-o", "rss=,cputime=,etime=", "-p", String(pid)], { encoding: "utf8" }).trim();
				const [rss, cpu, up] = out.split(/\s+/);
				return { rssMb: Number(rss) / 1024, cpuSec: seconds(cpu), upSec: seconds(up) };
			};
			try {
				const first = ps();
				const t0 = Date.now();
				await new Promise((r) => setTimeout(r, windowMs));
				const last = ps();
				let footprintMb = last.rssMb;
				try {
					const m = /phys_footprint:\s*([\d.]+)\s*(KB|MB|GB)/.exec(execFileSync("footprint", ["-p", String(pid)], { encoding: "utf8" }));
					if (m) footprintMb = Number(m[1]) * { KB: 1 / 1024, MB: 1, GB: 1024 }[m[2]];
				} catch {
					/* no footprint tool: the resident size stands */
				}
				return { ...last, footprintMb, windowCpuSec: last.cpuSec - first.cpuSec, windowSec: (Date.now() - t0) / 1000 };
			} catch {
				return null;
			}
		},
		/** The size in kilobytes of each folder (`du -sk`), by path; a folder `du` cannot read is left out. */
		sizeKb: (paths) => {
			const sizes = new Map();
			let out = "";
			try {
				out = execFileSync("du", ["-sk", ...paths], { encoding: "utf8", maxBuffer: 64 << 20, stdio: ["ignore", "pipe", "ignore"], timeout: 60_000 });
			} catch (e) {
				out = String(e?.stdout ?? "");
			}
			for (const l of out.split("\n")) {
				const m = /^(\d+)\t(.*)$/.exec(l);
				if (m) sizes.set(m[2], Number(m[1]));
			}
			return sizes;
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

const BATCH = 25;
const DU_BUDGET_MS = 90_000;

/**
 * The size in gigabytes of every folder the last walk left alone, measured with `du` from outside. A run sizes at most
 * `BATCH` folders at a time and stops after `budgetMs`; sizes are kept in `outside-du.json` so the next run goes on.
 * With every folder sized it is the sum (measured); with some sized it is the mean of the sized times the folders found
 * (estimated), the rule of src/left-alone.mjs; with none sized it is null. A folder inside another listed folder is counted in the outer one only.
 */
export function leftAloneGb({ dir, rows, probes, budgetMs = DU_BUDGET_MS, now = Date.now }) {
	const all = [...new Set(rows.flatMap((r) => ["kept", "never", "backstop"].flatMap((s) => (Array.isArray(r[s]) ? r[s] : []))))].sort();
	const paths = [];
	for (const p of all) if (!paths.length || !p.startsWith(`${paths[paths.length - 1]}/`)) paths.push(p);
	if (!paths.length) return null;
	const file = join(dir, "outside-du.json");
	const old = readJsonFile(file) ?? {};
	const kept = {};
	for (const p of paths) if (Number.isFinite(old[p]) && probes.pathExists(p)) kept[p] = old[p];
	const todo = paths.filter((p) => !(p in kept));
	const started = now();
	for (let i = 0; i < todo.length && now() - started < budgetMs; i += BATCH) {
		const batch = todo.slice(i, i + BATCH);
		const got = probes.sizeKb(batch);
		// A folder that is gone is 0; one `du` could not read stays unsized.
		for (const p of batch) if (got.has(p)) kept[p] = got.get(p);
		else if (!probes.pathExists(p)) kept[p] = 0;
	}
	try {
		writeJson(file, kept);
	} catch {
		/* the sizes are measured again next run */
	}
	const sizedPaths = paths.filter((p) => p in kept);
	const found = rows.reduce((n, r) => n + ["kept", "never", "backstop"].reduce((m, st) => m + (Array.isArray(r[st]) ? r[st].length : Number.isFinite(r.counts?.[st]) ? r.counts[st] : 0), 0), 0);
	return leftAlone({ bytes: sizedPaths.reduce((n, p) => n + kept[p] * 1024, 0), sized: sizedPaths.length, found: Math.max(found - (all.length - paths.length), paths.length) }).gb;
}

/** The spells (memory or CPU) in the raw log that overlap [from, to); two of one kind with start and end within 2 seconds are one. */
function spellCount(raw, from, to) {
	const kept = [];
	for (const k of ["memorySpell", "cpuSpell"]) {
		const found = raw.map((l) => l[k]).filter(Boolean).filter((s) => Date.parse(s.start) < to && Date.parse(s.end) >= from);
		found.sort((a, b) => Date.parse(a.start) - Date.parse(b.start));
		const mine = [];
		for (const s of found) if (!mine.some((o) => Math.abs(Date.parse(o.start) - Date.parse(s.start)) <= 2000 && Math.abs(Date.parse(o.end) - Date.parse(s.end)) <= 2000)) mine.push(s);
		kept.push(...mine);
	}
	return kept.length;
}

/** The outside reading of each number, from the raw Rust log and the machine. */
async function outsideNumbers({ dir, from, to, probes }) {
	const raw = rawLines(dir, "rust.log").filter((l) => l.act && typeof l.act === "object" && l.act.done && (l.act.act === "remove" || l.act.act === "end"));
	const spells = spellCount(rawLines(dir, "rust.log"), from, to);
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
	// A folder is back when the engine removed it again within a day (the app's rule); one a tool made again stays a right removal.
	const laterRemoves = raw.map((l, n) => ({ ...l.act, t: Date.parse(l.at), n })).filter((a) => a.act === "remove");
	const goneFolders = removes.filter((a) => !laterRemoves.some((b) => b.target === a.target && b.n > a.n && b.t - a.t <= 24 * HOUR));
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
	const rows = status?.rows ?? [];
	const listed = rows.flatMap((r) => r.clearable ?? []);
	// The walk lists only a part of its clearable folders but counts all of them: the listed ones still on disk, as a share of the listed, apply to the count.
	const counted = rows.reduce((n, r) => n + (Number.isFinite(r.counts?.clearable) ? r.counts.clearable : 0), 0);
	const stillThere = listed.filter((p) => probes.pathExists(p)).length;
	const walked = Date.parse(status?.at) >= from && Date.parse(status?.at) <= to;
	// memory-used and processor-used: the median of the Rust engine's own lines in the window, as the app reads them (one
	// window, one statistic: a peak in the window moves neither). With no line in the window, one reading of the engine now.
	const selfs = rawLines(dir, "rust.log").filter((l) => l.self && (l.engine === undefined || l.engine === "rust") && Date.parse(l.at) >= from && Date.parse(l.at) < to).map((l) => l.self);
	const mid = (xs) => {
		const v = xs.filter(Number.isFinite).sort((a, b) => a - b);
		return v.length ? (v.length % 2 ? v[(v.length - 1) / 2] : (v[v.length / 2 - 1] + v[v.length / 2]) / 2) : null;
	};
	const memLines = mid(selfs.map((x) => x.rssMb));
	const cpuLines = mid(selfs.map((x) => x.cpuPct));
	const pid = memLines === null || cpuLines === null ? await probes.enginePid(dir) : null;
	const use = pid ? await probes.usage(pid) : null;
	return {
		right,
		wrong: total - right,
		missed: walked && !listed.length && counted === 0 ? 0 : walked && listed.length ? Math.round((stillThere / listed.length) * Math.max(counted, listed.length)) : null,
		"left-alone": walked ? leftAloneGb({ dir, rows, probes }) : null,
		"disk-freed": sum(goneFolders.map((a) => a.freedBytes)),
		"memory-used": memLines !== null ? memLines : use ? Math.round(use.footprintMb) : null,
		"processor-used": cpuLines !== null ? Math.round(cpuLines * 100) / 100 : use?.windowSec > 0 ? Math.round((use.windowCpuSec / use.windowSec) * 10_000) / 100 : null,
		"memory-cleared": sum(goneEnds.map((a) => a.freedMb)),
		"programs-stopped": stopped.length,
		"processor-recovered": Math.round(sum(goneEnds.map((a) => a.freedCpuPct)) * 10) / 10,
		"hot-times": spells,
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
export const BAND = { "memory-used": { abs: 2, rel: 0.25 }, "processor-used": { abs: 0.5, rel: 0.5 }, missed: { abs: 5, rel: 0.05 }, "left-alone": { abs: 0.05, rel: 0.1 } };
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
 * Measures the 11 numbers for the last `hours` and adds one `outside` line for each. Gives `{ lines, node, rust, outside }`.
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
