/**
 * test/worktree-liveness.test.mjs — the "is a process inside?" guard,
 * src/worktree-liveness.mjs, against what lsof really prints.
 */

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, realpathSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { promisify } from "node:util";
import { LSOF_BIN, dirHasLiveCwd, liveCwds, parseLsofCwds } from "../src/worktree-liveness.mjs";

const execFileP = promisify(execFile);

test("a path that lsof prints as escaped bytes is read back", () => {
	const cwds = parseLsofCwds("p1\nfcwd\nn/x/caf\\xc3\\xa9/wt\np2\nfcwd\nn/x/plain\n");
	assert.equal(dirHasLiveCwd(cwds, "/x/café/wt"), true);
	assert.equal(dirHasLiveCwd(cwds, "/x/plain"), true);
	assert.equal(dirHasLiveCwd(cwds, "/x/cafe"), false);
	// A folder whose real name holds those characters still matches.
	assert.equal(dirHasLiveCwd(cwds, "/x/caf\\xc3\\xa9/wt"), true);
});

test("the real lsof sees a process inside a folder with a space and a non-ASCII name", { skip: existsSync(LSOF_BIN) ? false : `no ${LSOF_BIN}` }, async () => {
	const dir = join(realpathSync(mkdtempSync(join(tmpdir(), "liveness-"))), "café work");
	mkdirSync(dir);
	const child = spawn(process.execPath, ["-e", "process.stdout.write('up'); setInterval(() => {}, 1000)"], { cwd: dir, stdio: ["ignore", "pipe", "ignore"] });
	try {
		await new Promise((resolve, reject) => child.stdout.once("data", resolve).once("error", reject));
		// The C locale is what a scheduled job gets: lsof then escapes the name.
		const execImpl = (cmd, args, opts) => execFileP(cmd, args, { ...opts, env: { LC_ALL: "C" } });
		assert.equal(dirHasLiveCwd(await liveCwds({ execImpl }), dir), true);
	} finally {
		child.kill();
	}
});

test("every cwd reader returns the decoded path from one parser, and no other module runs lsof", async () => {
	const { cwdsOf, parseLsof } = await import("../src/platform/darwin.mjs");
	const out = "p41\nfcwd\nn/x/caf\\xc3\\xa9/wt\n";
	assert.equal(parseLsof(out).get(41).files[0].name, "/x/café/wt");
	assert.deepEqual([...(await cwdsOf([41], { execImpl: async () => ({ stdout: out }) }))], [[41, "/x/café/wt"]]);
	const { execFileSync } = await import("node:child_process");
	const hits = execFileSync("grep", ["-rlE", "\\bLSOF\\b|\"lsof\"|/usr/sbin/lsof", "src"], { encoding: "utf8" }).split("\n").filter(Boolean);
	assert.deepEqual(hits.filter((f) => !f.startsWith("src/platform/")), []);
});
