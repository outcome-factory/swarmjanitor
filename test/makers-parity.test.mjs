/**
 * The maker of a folder is the same in the Node and the Rust engine: both read src/makers.json, and both must give
 * each case of rust/tests/fixtures/maker-expected.json (rust/tests/makers_port.rs checks the Rust side).
 */
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { makerOf } from "../src/makers.mjs";

const CASES = JSON.parse(readFileSync(new URL("../rust/tests/fixtures/maker-expected.json", import.meta.url), "utf8"));

test("Node gives the maker the Rust engine is held to, for each planted folder", () => {
	assert.ok(CASES.length > 20);
	for (const { rule, path, maker } of CASES) assert.deepEqual(makerOf({ subject: "folder", path, rule }, { source: () => "unknown" }), maker, `${rule} ${path}`);
});

const PROCESSES = JSON.parse(readFileSync(new URL("../rust/tests/fixtures/maker-process-expected.json", import.meta.url), "utf8"));

test("Node names the maker of each planted process, and leaves an unknown one unknown", () => {
	assert.ok(PROCESSES.some((c) => c.maker.app === "unknown"));
	for (const { rule, command, maker } of PROCESSES) assert.deepEqual(makerOf({ subject: "process", command, rule }, { source: () => "unknown" }), maker, command);
});
