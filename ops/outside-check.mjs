// `node ops/outside-check.mjs [--dir <settings folder>] [--hours <n>] [--no-write]`: measures nine scorecard numbers for the
// Rust engine from outside (src/outside-check.mjs holds it), adds one `outside` line for each to results.jsonl and prints
// the Node, Rust and outside value of each. Exits 1 when one is false.
import { homedir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { outsideCheck } from "../src/outside-check.mjs";

if (process.argv[1] === fileURLToPath(import.meta.url)) {
	const arg = (name, fallback) => {
		const i = process.argv.indexOf(`--${name}`);
		return i > 0 ? process.argv[i + 1] : fallback;
	};
	const { lines } = await outsideCheck({ dir: arg("dir", join(homedir(), ".swarmjanitor")), hours: Number(arg("hours", 24)), write: !process.argv.includes("--no-write") });
	for (const l of lines) console.log(`${l.ok ? "ok   " : "FAIL "}${l.case}: node ${JSON.stringify(l.node)}, rust ${JSON.stringify(l.rust)}, outside ${JSON.stringify(l.outside)} (${l.reason})`);
	process.exit(lines.every((l) => l.ok) ? 0 : 1);
}
