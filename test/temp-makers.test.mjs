// The maker of a temp folder a test run leaves: the repository whose own tests use its name (src/temp-makers.mjs).

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { UNKNOWN, makerOf } from "../src/makers.mjs";
import { buildIndex, prefixesIn, tempMaker } from "../src/temp-makers.mjs";

const noSource = () => UNKNOWN;
const repoWith = (root, name, files) => {
	const repo = join(root, name);
	for (const [rel, text] of Object.entries(files)) {
		mkdirSync(join(repo, rel, ".."), { recursive: true });
		writeFileSync(join(repo, rel), text);
	}
	return repo;
};

test("prefixesIn reads the names tests give their temp folders", () => {
	const text = [
		'const d = mkdtempSync(join(tmpdir(), "no-skip-"));',
		"const e = await mkdtemp(path.join(os.tmpdir(), `host-state-core-${n}`));",
		"d=$(mktemp -d /tmp/push-guard-XXXXXX)",
		'const notTemp = "plain-name-";',
		'mkdtempSync(join(tmpdir(), "x-"));',
	].join("\n");
	assert.deepEqual([...prefixesIn(text)].sort(), ["host-state-core-", "no-skip-", "push-guard-"]);
});

test("a temp folder a known repository's tests make names that repository", () => {
	const root = mkdtempSync(join(tmpdir(), "tm-root-"));
	const a = repoWith(root, "gatekeeper", { "test/a.test.mjs": 'mkdtempSync(join(tmpdir(), "no-skip-"));' });
	const b = repoWith(root, "shipper", { "scripts/run.sh": "mktemp -d /tmp/push-guard-XXXXXX" });
	const index = buildIndex([a, b]);
	assert.equal(tempMaker("no-skip-4fZ2qa", index).name, "gatekeeper");
	const maker = makerOf({ path: "/tmp/push-guard-AbC123", rule: "temp-entries" }, { source: noSource, tempIndex: index });
	assert.equal(maker.app, "shipper");
	assert.equal(maker.company, UNKNOWN);
	const tested = makerOf({ path: "/tmp/no-skip-q1", rule: "test-folders" }, { source: noSource, tempIndex: index });
	assert.equal(tested.app, "gatekeeper");
});

test("a folder no fact names stays unknown, and so does a name two repositories use", () => {
	const root = mkdtempSync(join(tmpdir(), "tm-root-"));
	const a = repoWith(root, "one", { "test/a.test.mjs": 'mkdtempSync(join(tmpdir(), "shared-run-"));' });
	const b = repoWith(root, "two", { "test/b.test.mjs": 'mkdtempSync(join(tmpdir(), "shared-run-"));' });
	const index = buildIndex([a, b]);
	for (const path of ["/tmp/shared-run-abc", "/tmp/nobody-made-this", "/tmp/TemporaryDirectory.x1"]) {
		const m = makerOf({ path, rule: "temp-entries" }, { source: noSource, tempIndex: index });
		assert.deepEqual([m.app, m.company], [UNKNOWN, UNKNOWN], path);
	}
	// A rule that is not a temp rule never reads the index.
	assert.equal(makerOf({ path: "/w/shared-run-1", rule: "worktrees" }, { source: noSource, tempIndex: index }).app, "Git");
});
