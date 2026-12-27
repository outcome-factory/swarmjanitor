import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { readFileSync } from "node:fs";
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

// The jobs of ci.yml: the Mac checks run as two jobs at once, and the cheap Rust checks come before the release build.
const ci = readFileSync(fileURLToPath(new URL("../.github/workflows/ci.yml", import.meta.url)), "utf8");
const job = (name) => ci.split(/^  (?=[a-z]+:\n)/m).find((part) => part.startsWith(`${name}:`)) ?? "";

test("the Mac checks run as a Rust job and a Node and Swift job, and the ci job needs both", () => {
	const mac = job("mac"), node = job("node"), gate = job("ci");
	assert.match(node, /runs-on: macos-26/);
	assert.match(node, /needs\.linux\.outputs\.mac == 'all'/);
	assert.match(node, /swift test --package-path mac/);
	assert.match(node, /npm test/);
	assert.doesNotMatch(mac, /npm test|swift test/);
	assert.match(gate, /needs: \[linux, mac, node\]/);
	assert.match(gate, /NODE: \$\{\{ needs\.node\.result \}\}/);
});

test("cargo test and clippy run before the release build and the memory bar", () => {
	const mac = job("mac");
	const at = (text) => mac.indexOf(text);
	assert.ok(at("cargo test --locked") > 0 && at("cargo clippy") > 0);
	assert.ok(at("cargo test --locked") < at("cargo build --release"));
	assert.ok(at("cargo clippy") < at("cargo build --release"));
	assert.ok(at("cargo build --release") < at("Peak memory"));
});
