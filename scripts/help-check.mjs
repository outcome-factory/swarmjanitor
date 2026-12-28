// The separate check of the "how much it helped" panel (src/help.mjs, GET /v1/help), run by hand. The check itself is
// src/help-check.mjs, which the engine also runs each hour.
// Usage: node scripts/help-check.mjs [--dir <settings folder>] [--window 6h|1d|1w|1mo] [--now <time>] [--no-write]
// Prints one line for each number. Unless --no-write, appends the same lines to results.jsonl in the folder, append only,
// by its one writer (src/results.mjs): {"at","check":"help","case":"space|disk-full-date|memory|hot-time|maker-share","ok"}.
import { fileURLToPath } from "node:url";
import { compareHelp, plainNumbers } from "../src/help-check.mjs";
import { platform } from "../src/platform/index.mjs";
import { appendResult } from "../src/results.mjs";

export { compareHelp, plainNumbers };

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
