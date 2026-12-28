/**
 * src/window-check.mjs — the check "window-period": does the menu bar window get whole numbers for each period? It plants a
 * kept history of 40 days and an engine log of one day in a folder of its own (a temp folder, never the real settings
 * folder), reads /v1/counts and /v1/scorecard from the API code as the window does, compares each period (6h, day, week,
 * month) with the totals it planted, and adds one `{ at, check: "window-period", case, ok }` line for each period to the
 * results.jsonl of the real folder (src/results.mjs, the one writer). Run it with `node scripts/window-period-check.mjs`.
 */

import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createApi } from "./api.mjs";
import { appendResult } from "./results.mjs";
import { addAct, storeHours } from "./totals.mjs";

const HOUR = 3_600_000;
const DAY = 24 * HOUR;
const CASES = [["6h", "6h", "6h", 6], ["day", "day", "1d", 24], ["week", "week", "1w", 168], ["month", "month", "1mo", 720]];

/** Plants the folder and gives the acts it holds as `{ at, bytes }`. */
function plant(dir, now) {
	const acts = [];
	const hours = new Map();
	const put = (at, bytes) => {
		addAct(hours, at, { act: "remove", rule: "planted", target: "/planted", done: true, freedBytes: bytes });
		acts.push({ at, bytes });
	};
	for (let d = 1; d <= 40; d++) put(now - d * DAY - 3 * HOUR, d * 1e6);
	put(now - 2 * HOUR, 5e8);
	const log = [{ at: new Date(now - 20 * HOUR).toISOString(), start: true }, { at: new Date(now - 2 * HOUR).toISOString(), act: { act: "remove", rule: "planted", target: "/planted", done: true, freedBytes: 5e8 } }];
	writeFileSync(join(dir, "engine.log"), `${log.map((l) => JSON.stringify(l)).join("\n")}\n`);
	storeHours(dir, hours);
	return acts;
}

/**
 * Runs the check and adds its four lines to `resultsDir`. `afterPlant(folder)` may change the planted folder (a test uses it to
 * break one). Gives the lines written.
 */
export function checkWindowPeriods({ resultsDir, now = Date.now(), afterPlant = null } = {}) {
	const folder = mkdtempSync(join(tmpdir(), "window-period-"));
	const lines = [];
	try {
		const acts = plant(folder, now);
		afterPlant?.(folder);
		const api = createApi({ dir: folder, state: () => ({}), now: () => now });
		const counts = new Map(api.answer("/v1/counts").body.periods.map((p) => [p.period, p]));
		const windows = new Map(api.answer("/v1/scorecard").body.windows.map((w) => [w.window, w]));
		for (const [name, countsKey, window, hours] of CASES) {
			const inside = acts.filter((a) => a.at >= now - hours * HOUR);
			const bytes = inside.reduce((n, a) => n + a.bytes, 0);
			const c = counts.get(countsKey);
			const w = windows.get(window);
			const ok = c?.cleared === inside.length && c?.steppedIn === inside.length && w?.numbers?.diskFreedBytes === bytes && w?.numbers?.stepIns === inside.length && c?.coveredHours === hours && w?.coveredHours === hours;
			lines.push({ check: "window-period", case: name, ok });
		}
	} catch {
		for (const [name] of CASES) if (!lines.some((l) => l.case === name)) lines.push({ check: "window-period", case: name, ok: false });
	} finally {
		rmSync(folder, { recursive: true, force: true });
	}
	mkdirSync(resultsDir, { recursive: true });
	for (const line of lines) appendResult(resultsDir, line, { now: () => now });
	return lines;
}
