import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { plantedKeptCheck, readResults } from "../src/results.mjs";

const tmp = () => mkdtempSync(join(tmpdir(), "sj-planted-"));

test("a kept run adds one planted-kept line with no fault", () => {
	const dir = tmp();
	try {
		plantedKeptCheck({ dir, engine: "rust", planted: 3, lost: 0, update: true, hot: false });
		const [r, ...rest] = readResults(dir);
		assert.equal(rest.length, 0);
		assert.deepEqual({ ...r, at: 0 }, { at: 0, check: "planted-kept", engine: "rust", planted: 3, lost: 0, update: true, hot: false });
	} finally {
		rmSync(dir, { recursive: true, force: true });
	}
});

test("a lost item writes fault true, and a setting back to node writes a fault for rust", () => {
	const dir = tmp();
	try {
		plantedKeptCheck({ dir, engine: "rust", planted: 3, lost: 1, hot: true });
		assert.equal(readResults(dir)[0].fault, true);
		plantedKeptCheck({ dir, engine: "node", planted: 3, lost: 0 });
		const lines = readResults(dir);
		assert.equal(lines.length, 3);
		assert.equal(lines[1].engine, "rust");
		assert.equal(lines[1].fault, true);
		assert.equal(lines[2].engine, "node");
		assert.equal(lines[2].fault, undefined);
		plantedKeptCheck({ dir, engine: "node", planted: 3, lost: 0 });
		assert.equal(readResults(dir).length, 4);
	} finally {
		rmSync(dir, { recursive: true, force: true });
	}
});
