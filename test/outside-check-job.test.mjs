// The scheduled run of "outside": an hourly low-priority launchd job (settings.json `outsideCheck`), a lock that skips an
// overlapping run, one run after an update, and a run that fails writes nothing. launchctl is a fake against a made-up home.
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { lockFile, scheduled } from "../ops/outside-check.mjs";
import { OUTSIDE_CHECK_LABEL, ensureOutsideCheckJob, outsideCheckConfig, outsideCheckPlist } from "../src/outside-check-job.mjs";

const ROOT = fileURLToPath(new URL("..", import.meta.url));
const NODE = "/opt/made-up/bin/node";

function fakeLaunchctl(calls = []) {
	const loaded = new Set();
	const launchctl = (args) => {
		calls.push(args.join(" "));
		const [verb, target] = args;
		const label = verb === "bootstrap" ? basename(args[2], ".plist") : target.split("/").pop();
		if (verb === "print" || verb === "bootout") {
			if (!loaded.has(label)) throw new Error("not loaded");
			if (verb === "bootout") loaded.delete(label);
		} else if (verb === "bootstrap") loaded.add(label);
	};
	return { launchctl, uid: 501, calls };
}
const home = () => {
	const h = mkdtempSync(join(tmpdir(), "sj-outjob-"));
	mkdirSync(join(h, ".swarmjanitor"), { recursive: true });
	return h;
};

test("outside-job: the plist runs the script at load and every hour at the lowest priority", () => {
	const text = outsideCheckPlist({ checkout: "/co", node: NODE, logFile: "/l.log" });
	assert.match(text, /<key>StartInterval<\/key><integer>3600<\/integer>/);
	assert.match(text, /<key>RunAtLoad<\/key><true\/>/);
	assert.match(text, /<key>Nice<\/key><integer>15<\/integer>/);
	assert.ok(text.includes("/co/ops/outside-check.mjs") && text.includes("--scheduled"));
});

test("outside-job: on a checkout it is on, false turns it off, a broken setting is an error", () => {
	const h = home();
	const dir = join(h, ".swarmjanitor");
	assert.deepEqual(outsideCheckConfig(dir, ROOT), {});
	assert.equal(outsideCheckConfig(dir, undefined), null);
	writeFileSync(join(dir, "settings.json"), JSON.stringify({ outsideCheck: false }));
	assert.equal(outsideCheckConfig(dir, ROOT), null);
	writeFileSync(join(dir, "settings.json"), JSON.stringify({ outsideCheck: "yes" }));
	assert.ok(outsideCheckConfig(dir, ROOT).error);
});

test("outside-job: it loads once, changes nothing on a second start, and runs at once after an update", async () => {
	const h = home();
	const lc = fakeLaunchctl();
	const a = await ensureOutsideCheckJob({ home: h, root: ROOT, config: {}, commit: "c1", nodePath: NODE, ...lc });
	assert.deepEqual(a, { changed: true });
	assert.ok(existsSync(join(h, "Library", "LaunchAgents", `${OUTSIDE_CHECK_LABEL}.plist`)));
	assert.ok(!lc.calls.some((c) => c.startsWith("kickstart")));
	const b = await ensureOutsideCheckJob({ home: h, root: ROOT, config: {}, commit: "c1", nodePath: NODE, ...lc });
	assert.deepEqual(b, {});
	const c = await ensureOutsideCheckJob({ home: h, root: ROOT, config: {}, commit: "c2", nodePath: NODE, ...lc });
	assert.deepEqual(c, { ran: true });
	assert.ok(lc.calls.some((x) => x.startsWith("kickstart") && x.endsWith(OUTSIDE_CHECK_LABEL)));
	assert.equal(readFileSync(join(h, ".swarmjanitor", "outside-check.commit"), "utf8").trim(), "c2");
});

test("outside-job: a fresh lock skips the run, a run adds its lines once and frees the lock, a failure is no line", async () => {
	const dir = join(home(), ".swarmjanitor");
	let calls = 0;
	const check = async () => (calls++, { lines: [{ ok: true }, { ok: false }] });
	writeFileSync(lockFile(dir), String(Date.now()));
	assert.deepEqual(await scheduled({ dir, check }), { status: "skipped" });
	assert.equal(calls, 0);
	writeFileSync(lockFile(dir), String(Date.now() - 60 * 60_000));
	const r = await scheduled({ dir, check });
	assert.equal(r.status, "done");
	assert.equal(calls, 1);
	assert.equal(existsSync(lockFile(dir)), false);
	const bad = await scheduled({ dir, check: async () => { throw new Error("boom"); } });
	assert.deepEqual(bad, { status: "failed", error: "boom" });
	assert.equal(existsSync(lockFile(dir)), false);
});
