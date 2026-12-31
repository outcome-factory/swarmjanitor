// The "update" check: after each update of the Rust engine one line goes to results.jsonl; a refused folder makes it a fault.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { resultsFile, updateCheck } from "../src/results.mjs";
import { update } from "../src/setup.mjs";

const lines = (dir) => readFileSync(resultsFile(dir), "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l));
const dry = () => null;

function copy(tree) {
	const root = mkdtempSync(join(tmpdir(), "sj-upd-root-"));
	mkdirSync(join(root, ".git"));
	mkdirSync(join(root, "rust", "target", "release"), { recursive: true });
	writeFileSync(join(root, "rust", "Cargo.toml"), "# made-up crate");
	const cargo = () => writeFileSync(join(root, "rust", "target", "release", "swarmjanitor-rs"), `binary of ${tree.id}`);
	const git = (a) => (a[2] === "rev-parse" && a[3] === "HEAD:rust" ? `${tree.id}\n` : a[2] === "tag" ? "v0.1.0\n" : a[2] === "rev-list" ? "1\n" : a[2] === "rev-parse" ? "c1\n" : "");
	return { root, cargo, git };
}

test("a clean update adds one line with asked false and no fault", () => {
	const dir = mkdtempSync(join(tmpdir(), "sj-upd-"));
	updateCheck({ dir, commit: "abc123", readFolders: () => [], now: () => Date.parse("2026-12-27T10:00:00Z") });
	assert.deepEqual(lines(dir), [{ at: "2026-12-27T10:00:00.000Z", check: "update", engine: "rust", commit: "abc123", asked: false }]);
});

test("a folder that can no longer be read, or a reader that fails, makes the line asked true with a fault", () => {
	const dir = mkdtempSync(join(tmpdir(), "sj-upd-"));
	updateCheck({ dir, commit: "c2", readFolders: () => ["/made-up/folder"] });
	updateCheck({
		dir,
		commit: "c3",
		readFolders: () => {
			throw new Error("boom");
		},
	});
	const got = lines(dir);
	assert.equal(got.length, 2);
	for (const l of got) assert.deepEqual({ ...l, at: undefined, commit: undefined }, { at: undefined, check: "update", engine: "rust", commit: undefined, asked: true, fault: true });
	assert.ok(!readFileSync(resultsFile(dir), "utf8").includes("/made-up/folder"));
});

test("each update that builds the Rust engine adds one line; one with no build adds none; a refused folder is a fault", () => {
	const dir = mkdtempSync(join(tmpdir(), "sj-upd-"));
	writeFileSync(join(dir, "settings.json"), JSON.stringify({ autoUpdate: true }));
	const tree = { id: "t1" };
	const c = copy(tree);
	let refused = [];
	const run = () => update({ dir, root: c.root, auto: true, git: c.git, cargo: c.cargo, signing: () => "", launchctl: () => {}, uid: 501, dry, swift: () => {}, readFolders: () => refused });
	run();
	tree.id = "t2";
	run();
	assert.equal(lines(dir).length, 2);
	run(); // nothing changed: no build, no line
	assert.equal(lines(dir).length, 2);
	assert.ok(lines(dir).every((l) => l.check === "update" && l.engine === "rust" && l.asked === false && l.commit === "c1" && !("fault" in l)));
	tree.id = "t3";
	refused = ["/made-up/folder"];
	const r = run();
	const last = lines(dir)[2];
	assert.equal(last.asked, true);
	assert.equal(last.fault, true);
	assert.equal(r.problems.length, 1);
});
