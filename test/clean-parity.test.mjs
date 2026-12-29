/**
 * The Node engine cleans the tree that rust/tests/clean_port.rs plants for the Rust loop, and gives the same folders
 * removed, the same freed bytes in each act line, and the same day sums in report.json: both are pinned by
 * rust/tests/fixtures/clean-expected.json. The `maker` of an act line is not in the fixture (the Rust loop does not
 * write it yet).
 */
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { folderPrint, realAct } from "../src/act.mjs";
import { createReport, reportFile } from "../src/report.mjs";

const WANT = JSON.parse(readFileSync(new URL("../rust/tests/fixtures/clean-expected.json", import.meta.url), "utf8"));
const SIZES = { g0: 1000, g1: 2000, g2: 3000 };

test("Node removes the same folders and writes the same act lines and day sums as the Rust loop", async () => {
	const root = mkdtempSync(join(tmpdir(), "clean-parity-"));
	const dir = mkdtempSync(join(tmpdir(), "clean-parity-state-"));
	try {
		for (let g = 0; g < 6; g++) {
			mkdirSync(join(root, `g${g}`));
			writeFileSync(join(root, `g${g}`, "work.txt"), "planted");
		}
		const lines = [];
		const report = createReport({ log: (l) => l.act && lines.push(l.act), dir, now: () => 1000 });
		const act = realAct({ report, size: async (p) => SIZES[p.split("/").pop()] });
		// g0 to g2 may go; g3 is in use and g4 on the keep list (the judge keeps them: no act); g5 may go at first, then the fresh check finds it in use.
		for (const name of ["g0", "g1", "g2", "g5"]) {
			const path = join(root, name);
			const check = () => (name === "g5" ? "kept: in use" : null);
			await act({ path, rule: "worktrees", verdict: { remove: "finished" }, judged: folderPrint(path), item: { path, check } });
		}
		await report.stop();
		const left = readdirSync(root).filter((n) => n.startsWith("g")).sort();
		assert.deepEqual(left, WANT.left);
		const normal = lines.map(({ maker, ...rest }) => ({ ...rest, target: rest.target.replace(root, "<root>") }));
		assert.deepEqual(normal.sort((a, b) => a.target.localeCompare(b.target)), WANT.acts);
		const saved = JSON.parse(readFileSync(reportFile(dir), "utf8"));
		// `unknownBytes` follows the maker, which the Rust loop does not write yet.
		const sums = Object.fromEntries(Object.entries(saved.acts).map(([rule, { unknownBytes, ...sum }]) => [rule, sum]));
		assert.deepEqual(sums, WANT.day);
		for (const name of WANT.left) assert.ok(existsSync(join(root, name, "work.txt")));
	} finally {
		rmSync(root, { recursive: true, force: true });
		rmSync(dir, { recursive: true, force: true });
	}
});
