// The help check (src/help.mjs, GET /v1/help): works the five numbers out again from the raw engine log with plain sums
// of its own (nothing of src/help.mjs or src/after.mjs is used for them), asks the API code for the panel's numbers over
// the same window and compares. `scripts/help-check.mjs` runs it by hand; the engine runs `checkHelp` each hour.
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { createApi } from "./api.mjs";
import { caseValues, HELP_CASES } from "./help.mjs";
import { mergeActs } from "./totals.mjs";
import { appendResult, readResults } from "./results.mjs";
const DAY = 86_400_000;
const WINDOWS = { "6h": 6 * 3_600_000, "1d": DAY, "1w": 7 * DAY, "1mo": 30 * DAY };

// The lines of one log file and its older copy, parsed here with nothing of the panel's readers (src/jsonl-log.mjs, src/after.mjs).
const rawLines = (file) =>
	[`${file}.1`, file].flatMap((f) => {
		if (!existsSync(f)) return [];
		const out = [];
		for (const row of readFileSync(f, "utf8").split("\n")) {
			try {
				const l = JSON.parse(row);
				if (l && typeof l === "object" && Number.isFinite(Date.parse(l.at))) out.push(l);
			} catch {}
		}
		return out;
	});

/** The lines of both logs, oldest first: the Node engine's `engine.log`, and the act, spell and `self` lines of the light version's `rust.log`. */
function bothLogs(dir) {
	const node = rawLines(join(dir, "engine.log"));
	const light = rawLines(join(dir, "rust.log")).filter((l) => l.act || l.memorySpell || l.cpuSpell || l.self);
	const isAct = (l) => l.act && typeof l.act === "object";
	// An act that both logs hold counts once.
	const acts = mergeActs(node.filter(isAct), light.filter(isAct));
	const rest = [...node.filter((l) => !isAct(l)), ...light.filter((l) => !isAct(l))];
	return [...rest, ...acts].map((l, i) => [l, i]).sort((a, b) => Date.parse(a[0].at) - Date.parse(b[0].at) || a[1] - b[1]).map(([l]) => l);
}

/** The five numbers worked out from the raw lines of both logs, in the shape `caseValues` gives (null when empty). */
export function plainNumbers(dir, from, to) {
	return plainFrom(bothLogs(dir), from, to);
}

function plainFrom(all, from, to) {
	const t = (l) => Date.parse(l.at);
	const inside = all.filter((l) => t(l) >= from && t(l) < to);
	if (!inside.length) return Object.fromEntries(HELP_CASES.map((c) => [c, null]));

	// A removal of a folder that is removed again within a day won nothing; so does an ended process seen again within 10 minutes.
	const done = all.filter((l) => l.act?.done);
	// A process is the same one by rule and name, without its pid; a folder by its path.
	const keyOf = (a) => (a.subject === "process" ? `process:${a.rule}:${String(a.target).replace(/^\d+\s*/, "")}` : `folder:${a.target}`);
	// The done lines of each kind of act and key, oldest first: a line looks only at the later ones of its own group (the whole log for each line cost 11 s of CPU in an hour line).
	const groups = new Map();
	for (const l of [...done].sort((x, y) => t(x) - t(y))) {
		const g = `${l.act.act}|${keyOf(l.act)}`;
		if (groups.has(g)) groups.get(g).push(l);
		else groups.set(g, [l]);
	}
	const cameBack = (l) => {
		const list = groups.get(`${l.act.act}|${keyOf(l.act)}`);
		for (let i = list.indexOf(l) + 1; i < list.length; i++) {
			if (t(list[i]) - t(l) > DAY) return false;
			if (t(list[i]) > t(l)) return true;
		}
		return false;
	};
	const respawns = new Map();
	for (const o of all) {
		if (o.relief !== "respawning") continue;
		const name = String(o.name).replace(/^\d+\s*\((.*)\)$/, "$1");
		if (respawns.has(name)) respawns.get(name).push(t(o));
		else respawns.set(name, [t(o)]);
	}
	const respawned = (l) => {
		const name = String(l.act.target).replace(/^\d+\s*\((.*)\)$/, "$1");
		return (respawns.get(name) ?? []).some((at) => at >= t(l) && at - t(l) <= 600_000);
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
 * Compares the script's numbers with the panel's for one window. Gives `[{ case, ok, plain, panel, reason? }]`; a case is true
 * when the two are equal, or when both are empty and the logs hold acts (`reason` "none in window"); it is false
 * when only one side is empty or the two differ.
 */
export function compareHelp({ dir, now = Date.now(), window = "1w" }) {
	const ms = WINDOWS[window];
	if (!ms) throw new Error(`window is one of ${Object.keys(WINDOWS).join(", ")}`);
	const to = Math.floor(now / 60_000) * 60_000;
	const all = bothLogs(dir);
	const plain = plainFrom(all, to - ms, to);
	// A log that holds acts, none of them in the window, is a window with nothing cleared; a log with no act at all stays unproven.
	const hasActs = all.some((l) => l.act && typeof l.act === "object");
	const api = createApi({ dir, state: () => ({}), now: () => now });
	const answer = api.answer("/v1/help").body;
	const panel = caseValues(answer.windows?.find((w) => w.window === window));
	return HELP_CASES.map((c) => {
		const none = hasActs && plain[c] === null && panel[c] === null;
		const r = { case: c, ok: none || (plain[c] !== null && panel[c] !== null && plain[c] === panel[c]), plain: plain[c], panel: panel[c] };
		if (none) r.reason = "none in window";
		return r;
	});
}

const HOUR = 3_600_000;

/**
 * At the end of each hour: compares the five numbers over the last 6 hours and writes one
 * `{ at, check: "help", case, ok }` line for each case to results.jsonl. Nothing is written twice in one hour: when a
 * `help` line of the current hour is there, it writes nothing. Gives the lines written.
 */
export function checkHelp(dir, { now = Date.now(), window = "6h" } = {}) {
	const hourStart = Math.floor(now / HOUR) * HOUR;
	if (readResults(dir, hourStart).some((r) => r.check === "help")) return [];
	const written = [];
	for (const r of compareHelp({ dir, now, window })) {
		const line = { check: "help", case: r.case, ok: r.ok, plain: r.plain, panel: r.panel };
		if (r.reason) line.reason = r.reason;
		appendResult(dir, line, { now: () => now });
		written.push(line);
	}
	return written;
}
