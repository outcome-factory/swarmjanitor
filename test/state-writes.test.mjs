import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

const root = join(import.meta.dirname, "..");
const walk = (dir, ext) =>
	readdirSync(join(root, dir), { withFileTypes: true }).flatMap((e) =>
		e.isDirectory() ? walk(join(dir, e.name), ext) : e.name.endsWith(ext) ? [join(dir, e.name)] : [],
	);

// Files that may call the raw write: the writer itself, and writes that are not state files.
const NODE_OK = new Set([
	"src/state-file.mjs", // the writer
	"src/totals.mjs", // writes inside writeAtomic
	"src/settings.mjs", // writes the pid inside an open lock file
	"src/daemon.mjs", // lock file (flag wx) and empty end notices
	"src/platform/darwin.mjs", // launchd job file, not a state file
	"src/heavy-trial.mjs", // trial fixtures
	"src/canary.mjs", // canary fixtures
]);
const RUST_OK = new Set([
	"rust/src/replace.rs", // the writer
	"rust/src/owners/transcripts.rs", // a rebuilt packed list in a temp file, not a state file
	"rust/src/chk_outside.rs", // the outside check shares no code with the cleaning: it writes its own lock and size cache itself
	"rust/src/chk_virama.rs", // the drill plants its fixtures in a temporary folder; it writes no state file
]);
const RUST_OK_DIR = "rust/src/bin/"; // measurement programs that make fixtures

test("state writes: no src file writes a state file with writeFileSync outside state-file.mjs", () => {
	const bad = walk("src", ".mjs").filter((f) => !NODE_OK.has(f) && /\bwriteFileSync\(/.test(readFileSync(join(root, f), "utf8")));
	assert.deepEqual(bad, []);
});

test("state writes: no rust/src code writes a file with fs::write outside tests", () => {
	const bad = walk("rust/src", ".rs").filter((f) => {
		if (RUST_OK.has(f) || f.startsWith(RUST_OK_DIR)) return false;
		const text = readFileSync(join(root, f), "utf8");
		const code = text.split(/#\[cfg\(test\)\]/)[0];
		return /fs::write\(|File::create\(/.test(code);
	});
	assert.deepEqual(bad, []);
});
