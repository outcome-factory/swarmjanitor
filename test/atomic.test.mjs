import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { moveFile, writeFileAtomic } from "../src/atomic.mjs";

const home = () => mkdtempSync(join(tmpdir(), "atomic-"));

test("writes a string and leaves no temp file", () => {
	const d = home();
	writeFileAtomic(join(d, "a.json"), "one\n");
	assert.equal(readFileSync(join(d, "a.json"), "utf8"), "one\n");
	assert.deepEqual(readdirSync(d), ["a.json"]);
	rmSync(d, { recursive: true });
});

test("writes chunks from a callback", () => {
	const d = home();
	writeFileAtomic(join(d, "a"), (w) => {
		w("x");
		w("y");
	});
	assert.equal(readFileSync(join(d, "a"), "utf8"), "xy");
	rmSync(d, { recursive: true });
});

test("a throwing writer keeps the old file and removes its temp file", () => {
	const d = home();
	const f = join(d, "a");
	writeFileSync(f, "old");
	assert.throws(
		() =>
			writeFileAtomic(f, (w) => {
				w("half");
				throw new Error("boom");
			}),
		/boom/,
	);
	assert.equal(readFileSync(f, "utf8"), "old");
	assert.deepEqual(readdirSync(d), ["a"]);
	rmSync(d, { recursive: true });
});

test("a failed rename removes the temp file", () => {
	const d = home();
	const f = join(d, "missing", "a");
	assert.throws(() => writeFileAtomic(f, "x"));
	assert.deepEqual(readdirSync(d), []);
	rmSync(d, { recursive: true });
});

test("moveFile renames", () => {
	const d = home();
	writeFileSync(join(d, "a"), "1");
	moveFile(join(d, "a"), join(d, "b"));
	assert.deepEqual(readdirSync(d), ["b"]);
	rmSync(d, { recursive: true });
});
