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

test("Node code and its tests take the probe and the Mac-bound Node tests only", () => {
	for (const path of ["src/facts.json", "bin/swarmjanitor.mjs", "ops/ci-scope.mjs", "test/act.test.mjs", "test/_lib/engine-child.mjs"]) {
		assert.equal(scope([path]), "node", path);
		assert.equal(scope([path, "README.md", "docs/rust.md"]), "node", path);
		assert.equal(scope(["rust/src/walk.rs", path]), "all", path);
	}
});

test("a test file the Linux job runs takes no Mac, a Mac-bound one does", () => {
	assert.equal(scope(["test/walk.test.mjs", "README.md"]), "none");
	assert.equal(scope(["test/walk.test.mjs", "src/walk.mjs"]), "node");
	assert.equal(scope(["test/act.test.mjs"]), "node");
	assert.equal(scope(["test/sub/walk.test.mjs"]), "node");
});

test("everything else, and any path no rule names, takes every check", () => {
	for (const path of ["mac/Package.swift", "package.json", "docs/api/openapi.json", ".github/workflows/ci.yml", "scripts/new.md", "rusty/a.rs", "new-folder/a"]) {
		assert.equal(scope([path]), "all", path);
		assert.equal(scope(["rust/src/walk.rs", "README.md", path]), "all", path);
	}
});

test("the command reads NUL-separated paths, a path with a line break or quote included", () => {
	const run = (input) => spawnSync(process.execPath, [fileURLToPath(new URL("../ops/ci-scope.mjs", import.meta.url))], { input, encoding: "utf8" }).stdout;
	assert.equal(run("rust/src/a.rs\0docs/rust.md\0"), "rust\n");
	assert.equal(run("docs/a\nb.md\0src/\"x\".mjs\0"), "node\n");
	assert.equal(run("docs/a\nb.md\0new/\"x\".mjs\0"), "all\n");
	assert.equal(run(""), "none\n");
});

// The jobs of ci.yml: one Mac job (a second one waited hours in the Mac queue), and the cheap Rust checks come before the release build.
const ci = readFileSync(fileURLToPath(new URL("../.github/workflows/ci.yml", import.meta.url)), "utf8");
const job = (name) => ci.split(/^  (?=[a-z]+:\n)/m).find((part) => part.startsWith(`${name}:`)) ?? "";

test("the Mac checks run as one Mac job, Swift tests only for scope all, Rust checks never for scope node, and ci needs it", () => {
	const mac = job("mac"), gate = job("ci");
	assert.match(mac, /if: needs\.linux\.outputs\.mac != 'node'\n\s+run: cargo test --locked/);
	assert.match(mac, /if: needs\.linux\.outputs\.mac == 'node'\n\s+run: swift build --package-path mac --product swarmjanitor-probe/);
	assert.equal(job("node"), "");
	assert.equal((ci.match(/runs-on: macos/g) ?? []).length, 1);
	assert.match(mac, /if: needs\.linux\.outputs\.mac == 'all'\n\s+run: swift test --package-path mac/);
	assert.match(mac, /node --test/);
	assert.match(gate, /needs: \[linux, mac, shipsheet\]/);
	assert.doesNotMatch(gate, /needs\.node/);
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
	const { files, MAC_BOUND, MAC_SERIAL } = await import("../ops/node-tests.mjs");
	const all = readdirSync(fileURLToPath(new URL(".", import.meta.url))).filter((f) => f.endsWith(".test.mjs")).map((f) => `test/${f}`).sort();
	const mac = files("mac"), serial = files("mac-serial"), linux = files("linux");
	assert.deepEqual([...mac, ...serial, ...linux].sort(), all);
	assert.equal(mac.length + serial.length, MAC_BOUND.length);
	assert.equal(serial.length, MAC_SERIAL.length);
	assert.ok(MAC_SERIAL.every((f) => MAC_BOUND.includes(f)));
	assert.equal(new Set(MAC_BOUND).size, MAC_BOUND.length);
	assert.ok(linux.length > mac.length);
});

test("the Linux job runs the Node tests that need no Mac, and the mac job only the Mac-bound ones", () => {
	assert.match(job("linux"), /node ops\/node-tests\.mjs linux/);
	assert.match(job("mac"), /node ops\/node-tests\.mjs mac/);
	assert.doesNotMatch(job("mac"), /npm test/);
});

test("every run but a pull request has its own ci group, and the Rust-only scope runs each Linux test that names rust/", () => {
	const ci = readFileSync(fileURLToPath(new URL("../.github/workflows/ci.yml", import.meta.url)), "utf8");
	assert.match(ci, /group: ci-\$\{\{ github\.event_name == 'pull_request' && github\.ref \|\| github\.run_id \}\}/);
	assert.match(ci, /mac == 'rust'\n\s+run: node ops\/node-tests\.mjs linux \| xargs grep -l "rust\/"/);
});

test("the ci job does not run after a cancel, so a newer push leaves it cancelled, not red", () => {
	const gate = ci.slice(ci.indexOf("\n  ci:\n"));
	assert.match(gate, /^ {4}if: \$\{\{ !cancelled\(\) \}\}$/m);
	assert.doesNotMatch(gate, /always\(\)/);
	// A failing or wrongly skipped job still fails it.
	assert.match(gate, /test "\$LINUX" = success/);
	assert.match(gate, /test "\$MAC" = success/);
});

test("the Mac Node test step runs four files at once, but the files that time or measure the engine one at a time", () => {
	assert.match(job("mac"), /node ops\/node-tests\.mjs mac \| xargs node --test --test-concurrency=4 /);
	assert.match(job("mac"), /node ops\/node-tests\.mjs mac-serial \| xargs node --test --test-timeout/);
	assert.doesNotMatch(job("mac"), /mac-serial[^\n]*concurrency/);
});
