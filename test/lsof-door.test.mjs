import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { platform } from "../src/platform/index.mjs";
import { readCwd } from "../src/rules/runaway-agent-command.mjs";
import { readCwds } from "../src/virama.mjs";
import { liveCwds } from "../src/worktree-liveness.mjs";

// lsof prints a byte it cannot show as \xHH (a C-locale scheduled job): é is \xc3\xa9.
const OUT = "p41\nfcwd\nn/work/caf\\xc3\\xa9/wt\n";
const exec = async () => ({ stdout: OUT });

test("every cwd reader returns the decoded path of a name lsof escaped", async () => {
	assert.equal(platform.parseLsof(OUT).get(41).files[0].name, "/work/café/wt");
	assert.deepEqual(await readCwds([41], { execImpl: exec }), new Map([[41, "/work/café/wt"]]));
	assert.equal(await readCwd(41, { execImpl: exec }), "/work/café/wt");
	assert.ok((await liveCwds({ execImpl: exec })).includes("/work/café/wt"));
});

test("lsof: a gone pid keeps the output of the rest, no match is empty, a broken run is null", async () => {
	const fail = (code, stdout = "") => async () => { throw Object.assign(new Error("x"), { code, stdout }); };
	assert.equal(await platform.lsof(["-F", "p"], { execImpl: fail(1, "p1\n") }), "p1\n");
	assert.equal(await platform.lsof(["-F", "p"], { execImpl: fail(1) }), "");
	assert.equal(await platform.lsof(["-F", "p"], { execImpl: fail("ENOENT") }), null);
	assert.equal(await platform.lsof(["-F", "p"], { pids: [], execImpl: fail("ENOENT") }), "");
});

test("no module but the platform part runs lsof", () => {
	const walk = (d) => readdirSync(d, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? walk(join(d, e.name)) : [join(d, e.name)]));
	const bad = walk("src").filter((f) => f.endsWith(".mjs") && !f.endsWith("platform/darwin.mjs") && /["'`](?:\/usr\/sbin\/)?lsof["'`]|LSOF_BIN|\bLSOF\b/.test(readFileSync(f, "utf8").replace(/\/\*[\s\S]*?\*\/|\/\/.*$/gm, "")));
	assert.deepEqual(bad, []);
});
