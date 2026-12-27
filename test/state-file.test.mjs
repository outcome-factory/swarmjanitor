import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { readJson, writeAtomic, writeJson, writeText } from "../src/state-file.mjs";

const tmp = () => mkdtempSync(join(tmpdir(), "sj-state-"));

test("state-file: writeJson writes the value and a newline, and readJson reads it back", () => {
	const file = join(tmp(), "a.json");
	writeJson(file, { pid: 1, code: "x" });
	assert.equal(readFileSync(file, "utf8"), '{"pid":1,"code":"x"}\n');
	assert.deepEqual(readJson(file), { pid: 1, code: "x" });
	writeJson(file, { a: 1 }, { indent: "\t" });
	assert.equal(readFileSync(file, "utf8"), '{\n\t"a": 1\n}\n');
});

test("state-file: readJson gives null for a missing file and for text that is not JSON", () => {
	const dir = tmp();
	assert.equal(readJson(join(dir, "none.json")), null);
	writeFileSync(join(dir, "bad.json"), "{");
	assert.equal(readJson(join(dir, "bad.json")), null);
});

test("state-file: a write that fails leaves the old file and no temporary file", () => {
	const dir = tmp();
	const file = join(dir, "a.json");
	writeText(file, "old\n");
	assert.throws(() => writeAtomic(file, (fd) => { writeFileSync(fd, "half"); throw new Error("disk full"); }), /disk full/);
	assert.throws(() => writeJson(file, 1n));
	assert.equal(readFileSync(file, "utf8"), "old\n");
	assert.deepEqual(readdirSync(dir), ["a.json"]);
});

test("state-file: a file is never written in place: the rename swaps in a new file", () => {
	const dir = tmp();
	const file = join(dir, "engine.json");
	writeJson(file, { n: 1 });
	const before = statSync(file).ino;
	writeJson(file, { n: 2 });
	assert.notEqual(statSync(file).ino, before);
});

test("state-file: mode sets the permissions of the new file", () => {
	const file = join(tmp(), "k");
	writeText(file, "x", { mode: 0o600 });
	assert.equal(statSync(file).mode & 0o777, 0o600);
});

test("state-file: renameSync appears only in the state-file module and the log rolling", () => {
	const src = new URL("../src", import.meta.url).pathname;
	const hits = readdirSync(src, { recursive: true })
		.filter((f) => f.endsWith(".mjs") && /\brenameSync\(/.test(readFileSync(join(src, f), "utf8")))
		.sort();
	assert.deepEqual(hits, ["choices.mjs", "history.mjs", "state-file.mjs"]);
});
