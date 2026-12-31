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
	"process-rules", "results-removals", "rules-finished-board-runs", "rules-rebuildable-folders", "rules-worktrees", "slow", "spotlight", "temp-guards",
].map((name) => `test/${name}.test.mjs`);

// The Mac files that time a walk, or measure memory or CPU of the engine: run beside other files they fail on noise, so the
// Mac job runs them one at a time ("mac-serial") and every other Mac file four at a time ("mac").
export const MAC_SERIAL = [
	"cache-load-memory", "daemon", "engine-memory", "engine-memory-flat", "engine-memory-goes", "engine-memory-goes-cut",
	"engine-memory-restart", "engine-memory-slow", "engine-outside-heap", "finder-memory", "heavy-trial", "plain-copy-memory",
	"pressure", "slow", "spotlight",
].map((name) => `test/${name}.test.mjs`);

/** The test files of one system: "mac" (at four at once), "mac-serial" (one at a time) or "linux". */
export function files(system, all = readdirSync(fileURLToPath(new URL("../test", import.meta.url))).filter((f) => f.endsWith(".test.mjs")).map((f) => `test/${f}`).sort()) {
	if (system === "mac-serial") return all.filter((f) => MAC_SERIAL.includes(f));
	if (system === "mac") return all.filter((f) => MAC_BOUND.includes(f) && !MAC_SERIAL.includes(f));
	return all.filter((f) => !MAC_BOUND.includes(f));
}

if (process.argv[1] === fileURLToPath(import.meta.url)) console.log(files(process.argv[2]).join("\n"));
