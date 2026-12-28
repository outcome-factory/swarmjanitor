// Which Mac checks a change needs, from the paths it touches. CI calls it: GitHub runs few Mac jobs at once, so a
// change takes one only when its code can act differently there. A path no rule names gets every check.
import { fileURLToPath } from "node:url";
import { MAC_BOUND } from "./node-tests.mjs";

// Words and pictures: the Linux job runs the tests that read them. docs/api/ is the contract the app and engine are tested on.
const WORDS = /^(docs\/(?!api\/)|\.github\/notes\/|[^/]+\.md$|LICENSE$)/;

// A test file the Linux job runs: no Mac check reads it.
const linuxTest = (p) => /^test\/[^/]+\.test\.mjs$/.test(p) && !MAC_BOUND.includes(p);
// Node code and its tests: the Rust and Swift checks read none of it. The Mac job still builds the probe and runs the Mac-bound Node tests.
const NODE = /^(src|test|ops|bin)\//;

/** "none": no Mac job. "rust": the Rust checks on a Mac. "node": the probe and the Mac-bound Node tests on a Mac. "all": every check on a Mac. */
export function scope(paths) {
	const code = paths.filter((p) => !WORDS.test(p) && !linuxTest(p));
	if (code.length === 0) return "none";
	if (code.every((p) => p.startsWith("rust/"))) return "rust";
	return code.every((p) => NODE.test(p)) ? "node" : "all";
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
	let text = "";
	for await (const part of process.stdin) text += part;
	console.log(scope(text.split("\0").filter(Boolean)));
}
