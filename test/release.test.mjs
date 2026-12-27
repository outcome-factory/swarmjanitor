// The daily release: a new version only when what an installed copy runs changed.
import assert from "node:assert/strict";
import { test } from "node:test";
import { nextVersion, releaseFor } from "../ops/release.mjs";

test("release-next-version: the first is v0.1.0, then the last number counts up", () => {
	assert.equal(nextVersion(null), "v0.1.0");
	assert.equal(nextVersion("v0.1.9"), "v0.1.10");
});

test("release-only-installed-code: words, tests and CI files make no release; engine, probe and Rust code do", () => {
	const last = "v0.1.0";
	assert.equal(releaseFor({ last: null, paths: [] }), "v0.1.0");
	assert.equal(releaseFor({ last, paths: [] }), null);
	assert.equal(releaseFor({ last, paths: ["README.md", "docs/rust.md", "test/setup.test.mjs", "mac/Tests/a.swift", "rust/tests/a.rs", ".github/workflows/ci.yml"] }), null);
	for (const p of ["src/setup.mjs", "bin/swarmjanitor.mjs", "mac/Sources/a.swift", "rust/src/main.rs", "package.json"]) assert.equal(releaseFor({ last, paths: ["README.md", p] }), "v0.1.1", p);
});
