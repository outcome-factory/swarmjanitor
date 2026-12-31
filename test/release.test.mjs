// The release rule: a new version only when what an installed copy runs changed.
import assert from "node:assert/strict";
import { test } from "node:test";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { INSTALLED, NODE_ENGINE, RUST_ENGINE, decide, nextVersion, releaseFor } from "../ops/release.mjs";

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

// A made-up repository: each merge is one commit; a release is a tag on the commit that held it.
function repo() {
	const dir = mkdtempSync(join(tmpdir(), "sj-release-"));
	const git = (...args) => execFileSync("git", ["-C", dir, "-c", "user.name=made-up", "-c", "user.email=made-up@example.invalid", ...args], { encoding: "utf8" });
	git("init", "-q", "-b", "main");
	let n = 0;
	const merge = (...files) => {
		for (const f of files) {
			mkdirSync(dirname(join(dir, f)), { recursive: true });
			writeFileSync(join(dir, f), `change ${++n}\n`);
		}
		git("add", "-A");
		git("commit", "-q", "-m", `merge ${n}`);
		return git("rev-parse", "HEAD").trim();
	};
	// What release.yml does for a push: decide at that commit, and tag the version it names.
	const push = (sha) => {
		git("checkout", "-q", sha);
		const version = decide(git);
		if (version) git("tag", version, sha);
		git("checkout", "-q", "main");
		return version;
	};
	return { merge, push };
}

test("release-on-merge: a merge of a file users run is due at once; a merge of words, tests or CI files is not", () => {
	const r = repo();
	assert.equal(r.push(r.merge("src/a.mjs")), "v0.1.0");
	assert.equal(r.push(r.merge("README.md", "test/a.test.mjs", ".github/workflows/ci.yml")), "");
	assert.equal(r.push(r.merge("rust/src/a.rs")), "v0.1.1");
});

test("release-two-merges-close-together: each run covers the changes since the newest release, so no version repeats and none is skipped", () => {
	const r = repo();
	r.push(r.merge("src/a.mjs"));
	const first = r.merge("src/b.mjs");
	const second = r.merge("bin/c.mjs");
	// The run of the second merge finishes first: it releases both changes. The late run of the first merge is behind the release and does nothing.
	assert.equal(r.push(second), "v0.1.1");
	assert.equal(r.push(first), "");
	// Runs in order, one change each: two versions.
	assert.equal(r.push(r.merge("src/d.mjs")), "v0.1.2");
	assert.equal(r.push(r.merge("src/e.mjs")), "v0.1.3");
});

test("release-repeated-run: a second run of the same commit releases nothing", () => {
	const r = repo();
	const sha = r.merge("src/a.mjs");
	assert.equal(r.push(sha), "v0.1.0");
	assert.equal(r.push(sha), "");
	const next = r.merge("mac/Sources/a.swift");
	assert.equal(r.push(next), "v0.1.1");
	assert.equal(r.push(next), "");
});

test("release-missed-earlier: a change whose run never released is covered by the next run, even a run of words only", () => {
	const r = repo();
	r.push(r.merge("src/a.mjs"));
	r.merge("src/missed.mjs");
	// No run released the missed merge (it failed or was cancelled); a later merge of words alone still releases it.
	assert.equal(r.push(r.merge("docs/a.md")), "v0.1.1");
});

test("release-one-list: the Node and Rust lists make the installed list, and tests of either release nothing", () => {
	assert.ok(NODE_ENGINE.test("src/setup.mjs") && !NODE_ENGINE.test("rust/src/a.rs"));
	assert.ok(RUST_ENGINE.test("rust/Cargo.lock") && !RUST_ENGINE.test("rust/tests/a.rs") && !RUST_ENGINE.test("src/a.mjs"));
	assert.ok(RUST_ENGINE.test("src/facts.json") && RUST_ENGINE.test("src/makers.json") && !RUST_ENGINE.test("src/other.json"));
	for (const p of ["src/a.mjs", "rust/src/a.rs", "package.json", "mac/Sources/a.swift"]) assert.ok(INSTALLED.test(p), p);
	for (const p of ["mac/Tests/a.swift", "rust/tests/a.rs", "test/a.mjs", "ops/ci-scope.mjs"]) assert.ok(!INSTALLED.test(p), p);
});

test("release-no-schedule: main starts the release workflow on each push, no schedule or finished run does, and the pull request shows `release due`", () => {
	const read = (f) => readFileSync(fileURLToPath(new URL(`../.github/workflows/${f}`, import.meta.url)), "utf8");
	const release = read("release.yml");
	assert.match(release, /^on:\n {2}push:\n {4}branches: \[main\]\n {2}workflow_dispatch:/m);
	assert.doesNotMatch(release, /^\s*(schedule|workflow_run):/m);
	assert.match(release, /cancel-in-progress: false/);
	const ci = read("ci.yml");
	assert.match(ci, /^ {2}release-due:\n {4}name: release due\n/m);
	assert.match(ci, /needs\.linux\.outputs\.release != ''/);
	// Not required: the `ci` check does not wait for it.
	assert.match(ci, /^ {4}needs: \[linux, mac\]$/m);
});
