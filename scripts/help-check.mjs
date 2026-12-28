// The separate check of the "how much it helped" panel (src/help.mjs, GET /v1/help).
// It reads the engine log itself, works the five numbers out again with plain sums of its own (it imports nothing of
// src/help.mjs or src/after.mjs for them), asks the API code for the panel's numbers over the same window, and compares.
// Usage: node scripts/help-check.mjs [--dir <settings folder>] [--window 6h|1d|1w|1mo] [--now <time>] [--no-write]
// Prints one line for each number. Unless --no-write, appends the same lines to results.jsonl in the folder, append only,
// by its one writer (src/results.mjs): {"at","check":"help","case":"space|disk-full-date|memory|hot-time|maker-share","ok"}.
// A number that is empty (nothing read, or none on either side) is false.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { createApi } from "../src/api.mjs";
import { caseValues, HELP_CASES } from "../src/help.mjs";
import { platform } from "../src/platform/index.mjs";
import { appendResult } from "../src/results.mjs";

const DAY = 86_400_000;
const WINDOWS = { "6h": 6 * 3_600_000, "1d": DAY, "1w": 7 * DAY, "1mo": 30 * DAY };

/** The JSON lines of one file, oldest first; a file that is not there gives none. */
function lines(path) {
	try {
		return readFileSync(path, "utf8").split("\n").filter(Boolean).flatMap((t) => {
			try {
				return [JSON.parse(t)];
			} catch {
				return [];
			}
		});
	} catch {
		return [];
	}
}

/** The five numbers worked out from the raw engine log, in the shape `caseValues` gives (null when empty). */
export function plainNumbers(dir, from, to) {
	const all = [...lines(join(dir, "engine.log.1")), ...lines(join(dir, "engine.log"))];
	const t = (l) => Date.parse(l.at);
	const inside = all.filter((l) => t(l) >= from && t(l) < to);
	if (!inside.length) return Object.fromEntries(HELP_CASES.map((c) => [c, null]));

	// A removal of a folder that is removed again within a day won nothing; so does an ended process seen again within 10 minutes.
	const done = all.filter((l) => l.act?.done);
	const cameBack = (l) => done.some((o) => o !== l && t(o) > t(l) && t(o) - t(l) <= DAY && o.act.act === l.act.act && o.act.target === l.act.target);
	const respawned = (l) => {
		const name = String(l.act.target).replace(/^\d+\s*\((.*)\)$/, "$1");
		return all.some((o) => o.relief === "respawning" && String(o.name).replace(/^\d+\s*\((.*)\)$/, "$1") === name && t(o) >= t(l) && t(o) - t(l) <= 600_000);
	};
	const won = inside.filter((l) => l.act?.done && !cameBack(l) && !(l.act.act === "end" && respawned(l)));
	const removals = won.filter((l) => l.act.act === "remove" && l.act.freedBytes > 0);

	let space = 0;
	for (const l of removals) space += l.act.freedBytes;
	// A process ended more than once is one process.
	const ended = new Map(won.filter((l) => l.act.act === "end").map((l) => [l.act.target, l.act.freedMb ?? 0]));
	let memory = 0;
	for (const mb of ended.values()) memory += mb;

	// Hot time: every spell cut to the window, joined where they overlap.
	const spans = [];
	for (const l of all) {
		for (const s of [l.memorySpell, l.cpuSpell]) {
			if (!s) continue;
			const a = Math.max(Date.parse(s.start), from);
			const b = Math.min(Date.parse(s.end), to);
			if (b > a) spans.push([a, b]);
		}
	}
	spans.sort((x, y) => x[0] - y[0]);
	let hotMs = 0;
	let open = null;
	for (const [a, b] of spans) {
		if (open && a <= open[1]) open[1] = Math.max(open[1], b);
		else {
			if (open) hotMs += open[1] - open[0];
			open = [a, b];
		}
	}
	if (open) hotMs += open[1] - open[0];

	// Disk: free space at each reading less everything cleared up to then.
	let cleared = 0;
	const left = [];
	for (const l of [...inside].sort((x, y) => t(x) - t(y))) {
		if (removals.includes(l)) cleared += l.act.freedBytes;
		if (Number.isFinite(l.disk?.lowestBytes)) left.push([t(l), l.disk.lowestBytes - cleared]);
	}
	let full = null;
	const hit = left.find(([, v]) => v <= 0);
	if (hit) full = new Date(hit[0]).toISOString();
	else if (left.length > 1) {
		const [t0, v0] = left[0];
		const [t1, v1] = left[left.length - 1];
		const slope = (v1 - v0) / (t1 - t0);
		if (slope < 0) full = new Date(t1 + v1 / -slope).toISOString();
	}

	// Shares of the space won by company and by source.
	const share = (field) => {
		const by = new Map();
		for (const l of removals) {
			const name = typeof l.act.maker?.[field] === "string" && l.act.maker[field] ? l.act.maker[field] : "unknown";
			by.set(name, (by.get(name) ?? 0) + l.act.freedBytes);
		}
		return [...by].sort((x, y) => y[1] - x[1] || (x[0] < y[0] ? -1 : 1)).map(([name, bytes]) => ({ name, bytes, share: Math.round((bytes / space) * 1000) / 10 }));
	};

	return {
		space: space > 0 ? space : null,
		"disk-full-date": full,
		memory: memory > 0 ? memory : null,
		"hot-time": hotMs > 0 ? Math.round(hotMs / 1000) : null,
		"maker-share": removals.length ? JSON.stringify([share("company"), share("source")]) : null,
	};
}

/**
 * Compares the script's numbers with the panel's for one window. Gives `[{ case, ok, plain, panel }]`; a case is false
 * when either side is empty or the two differ.
 */
export function compareHelp({ dir, now = Date.now(), window = "1w" }) {
	const ms = WINDOWS[window];
	if (!ms) throw new Error(`window is one of ${Object.keys(WINDOWS).join(", ")}`);
	const to = Math.floor(now / 60_000) * 60_000;
	const plain = plainNumbers(dir, to - ms, to);
	const api = createApi({ dir, state: () => ({}), now: () => now });
	const answer = api.answer("/v1/help").body;
	const panel = caseValues(answer.windows?.find((w) => w.window === window));
	return HELP_CASES.map((c) => ({ case: c, ok: plain[c] !== null && panel[c] !== null && plain[c] === panel[c], plain: plain[c], panel: panel[c] }));
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
	const arg = (name) => process.argv[process.argv.indexOf(name) + 1];
	const has = (name) => process.argv.includes(name);
	const dir = has("--dir") ? arg("--dir") : platform.settingsDir();
	const now = has("--now") ? Date.parse(arg("--now")) : Date.now();
	const window = has("--window") ? arg("--window") : "1w";
	const results = compareHelp({ dir, now, window });
	for (const r of results) console.log(`${r.ok ? "ok  " : "FAIL"} ${r.case}`);
	if (!has("--no-write")) for (const r of results) appendResult(dir, { check: "help", case: r.case, ok: r.ok }, { now: () => now });
	process.exit(results.every((r) => r.ok) ? 0 : 1);
}
