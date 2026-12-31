// The one list of Rust build inputs: the release rule and the update's build key both read it.
import assert from "node:assert/strict";
import { test } from "node:test";
import { RUST_ENGINE } from "../ops/release.mjs";
import { RUST_INPUTS, RUST_INPUT_SKIPPED, isRustInput, rustInputRevs } from "../src/rust-inputs.mjs";
import { readFileSync } from "node:fs";

test("rust-inputs-one-list: the release rule matches each input and the build key names each one", () => {
	for (const rev of rustInputRevs()) {
		const sample = rev === "rust" ? "rust/Cargo.lock" : rev;
		assert.ok(RUST_ENGINE.test(sample), sample);
	}
	assert.equal(rustInputRevs().length, RUST_INPUTS.length);
	for (const s of RUST_INPUT_SKIPPED) assert.ok(!RUST_ENGINE.test(`${s}a.rs`));
	assert.ok(!isRustInput("src/other.json") && !isRustInput("src/a.mjs"));
});

test("rust-inputs-build-key: buildRust in src/setup.mjs takes its git ids from the list, with no path of its own", () => {
	const text = readFileSync(new URL("../src/setup.mjs", import.meta.url), "utf8");
	assert.match(text, /rustInputRevs\(\)/);
	assert.doesNotMatch(text, /HEAD:src\/(facts|makers)\.json/);
	assert.doesNotMatch(readFileSync(new URL("../ops/release.mjs", import.meta.url), "utf8"), /facts\|makers/);
});
