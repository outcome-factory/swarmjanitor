import test from "node:test";
import assert from "node:assert/strict";
import { holes, newHoles } from "../.github/scripts/osv-new.mjs";

const report = (...found) => ({
	results: [{ packages: found.map(([name, version, ...ids]) => ({ package: { name, version }, vulnerabilities: ids.map((id) => ({ id })) })) }],
});

test("a hole is one advisory on one package version", () => {
	assert.deepEqual([...holes(report(["libx", "1.0.0", "A-1", "A-2"]))], ["libx@1.0.0 A-1", "libx@1.0.0 A-2"]);
	assert.equal(holes({}).size, 0);
});

test("only a hole the base does not have is new", () => {
	const base = report(["libx", "1.0.0", "A-1"]);
	const head = report(["libx", "1.0.0", "A-1"], ["liby", "2.0.0", "B-9"]);
	assert.deepEqual(newHoles(head, base), ["liby@2.0.0 B-9"]);
	assert.deepEqual(newHoles(base, head), []);
});

test("a new version of a package with the same advisory is a new hole", () => {
	assert.deepEqual(newHoles(report(["libx", "1.1.0", "A-1"]), report(["libx", "1.0.0", "A-1"])), ["libx@1.1.0 A-1"]);
});
