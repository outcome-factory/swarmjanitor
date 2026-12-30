// `node ops/score-check.mjs [--dir <settings folder>] [--hours <n>]`: runs the score check by hand (src/score-check.mjs
// holds it; the engine runs it each hour on its own). Prints each number and exits 1 when one is false.
import { homedir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { CASES, FIELD, scoreCheck } from "../src/score-check.mjs";

export { CASES, scoreCheck };

if (process.argv[1] === fileURLToPath(import.meta.url)) {
	const arg = (name, fallback) => {
		const i = process.argv.indexOf(`--${name}`);
		return i > 0 ? process.argv[i + 1] : fallback;
	};
	const { lines, app, script } = scoreCheck({ dir: arg("dir", join(homedir(), ".swarmjanitor")), hours: Number(arg("hours", 6)) });
	for (const l of lines) console.log(`${l.ok ? "ok   " : "FAIL "}${l.case}: app ${JSON.stringify(app[FIELD[l.case]])}, script ${JSON.stringify(script[l.case])}`);
	process.exit(lines.every((l) => l.ok) ? 0 : 1);
}
