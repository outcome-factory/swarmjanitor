import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { scope } from "../ops/ci-scope.mjs";

test("words and pictures take no Mac", () => {
	assert.equal(scope(["README.md", "AGENTS.md", "LICENSE", "docs/rust.md", "docs/rust-experiments/a.md", ".github/notes/scorecard.svg"]), "none");
	assert.equal(scope([]), "none");
});

test("Rust code, with or without its document, takes the Rust checks only", () => {
	assert.equal(scope(["rust/src/walk.rs"]), "rust");
	assert.equal(scope(["docs/rust.md", "rust/Cargo.lock", "rust/tests/fixtures/walk-50k.json"]), "rust");
});

test("everything else, and any path no rule names, takes every check", () => {
	for (const path of ["src/facts.json", "bin/swarmjanitor.mjs", "mac/Package.swift", "test/walk.test.mjs", "ops/ci-scope.mjs", "package.json", "docs/api/openapi.json", ".github/workflows/ci.yml", "scripts/new.md", "rusty/a.rs", "new-folder/a"]) {
		assert.equal(scope([path]), "all", path);
		assert.equal(scope(["rust/src/walk.rs", "README.md", path]), "all", path);
	}
});

test("the command reads NUL-separated paths, a path with a line break or quote included", () => {
	const run = (input) => spawnSync(process.execPath, [fileURLToPath(new URL("../ops/ci-scope.mjs", import.meta.url))], { input, encoding: "utf8" }).stdout;
	assert.equal(run("rust/src/a.rs\0docs/rust.md\0"), "rust\n");
	assert.equal(run("docs/a\nb.md\0src/\"x\".mjs\0"), "all\n");
	assert.equal(run(""), "none\n");
});

// The jobs of ci.yml: the Mac checks run as one job, and the cheap Rust checks come before the release build.
const ci = readFileSync(fileURLToPath(new URL("../.github/workflows/ci.yml", import.meta.url)), "utf8");
const job = (name) => ci.split(/^  (?=[a-z]+:\n)/m).find((part) => part.startsWith(`${name}:`)) ?? "";

test("one Mac job holds the Rust checks, the Swift tests and the Mac-bound Node tests, and the ci job needs it", () => {
	const mac = job("mac"), gate = job("ci");
	assert.equal(job("node"), "");
	assert.equal((ci.match(/runs-on: macos/g) ?? []).length, 1);
	assert.match(mac, /runs-on: macos-26/);
	assert.match(mac, /if: needs\.linux\.outputs\.mac == 'all'\n\s+run: swift test --package-path mac/);
	assert.match(mac, /if: needs\.linux\.outputs\.mac == 'all'\n\s+run: node ops\/node-tests\.mjs mac/);
	assert.match(mac, /cargo test --locked -- --nocapture/);
	assert.match(gate, /needs: \[linux, mac\]/);
	assert.doesNotMatch(gate, /NODE/);
	assert.match(gate, /rust\|all\) test "\$MAC" = success/);
});

test("cargo test and clippy run before the release build and the memory bar", () => {
	const mac = job("mac");
	const at = (text) => mac.indexOf(text);
	assert.ok(at("cargo test --locked") > 0 && at("cargo clippy") > 0);
	assert.ok(at("cargo test --locked") < at("cargo build --release"));
	assert.ok(at("cargo clippy") < at("cargo build --release"));
	assert.ok(at("cargo build --release") < at("Peak memory"));
});

// The Node tests split between the systems: each file runs once, and the Mac job takes only the files that need a Mac.
test("every Node test file runs on exactly one system, and the Mac list names real files", async () => {
	const { files, MAC_BOUND } = await import("../ops/node-tests.mjs");
	const all = readdirSync(fileURLToPath(new URL(".", import.meta.url))).filter((f) => f.endsWith(".test.mjs")).map((f) => `test/${f}`).sort();
	const mac = files("mac"), linux = files("linux");
	assert.deepEqual([...mac, ...linux].sort(), all);
	assert.equal(mac.length, MAC_BOUND.length);
	assert.equal(new Set(MAC_BOUND).size, MAC_BOUND.length);
	assert.ok(linux.length > mac.length);
});

test("the Linux job runs the Node tests that need no Mac, and the Mac job only the Mac-bound ones", () => {
	assert.match(job("linux"), /node ops\/node-tests\.mjs linux/);
	assert.match(job("mac"), /node ops\/node-tests\.mjs mac/);
	assert.doesNotMatch(job("mac"), /npm test/);
});
