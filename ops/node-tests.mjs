// Which Node test files run on which system. CI calls it: GitHub runs few Mac jobs at once, so the Mac job takes only the test
// files that act differently off a Mac; the Linux job takes every other file. Together they are every file of test/, once.
// The list was found by running the whole suite on Linux: each file below fails there (the macOS probe, launchd, lsof, ps, folders of a Mac).
// A new test file runs on Linux until it fails there; then its name goes in this list.
import { readdirSync } from "node:fs";
import { fileURLToPath } from "node:url";

export const MAC_BOUND = [
	"act", "api", "before", "cache-load-memory", "canary", "daemon", "engine", "engine-memory", "engine-memory-flat",
	"engine-memory-goes", "engine-memory-goes-cut", "engine-memory-restart", "engine-memory-slow", "engine-outside-heap",
	"error-tickets-job", "every-kind", "explain", "finder-memory", "heavy-trial", "plain-copy-memory", "platform", "pressure",
	"process-rules", "results-removals", "rules-finished-board-runs", "rules-rebuildable-folders", "rules-worktrees", "slow", "spotlight",
].map((name) => `test/${name}.test.mjs`);

/** The test files of one system: "mac" or "linux". */
export function files(system, all = readdirSync(fileURLToPath(new URL("../test", import.meta.url))).filter((f) => f.endsWith(".test.mjs")).map((f) => `test/${f}`).sort()) {
	return all.filter((f) => MAC_BOUND.includes(f) === (system === "mac"));
}

if (process.argv[1] === fileURLToPath(import.meta.url)) console.log(files(process.argv[2]).join("\n"));
