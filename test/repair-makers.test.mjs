// The repair of old act lines (src/repair-makers.mjs): an unknown maker is named, a named act is untouched, a second run
// changes nothing, and the rules for the temp folder kinds name their maker.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { UNKNOWN, makerOf } from "../src/makers.mjs";
import { repairMakers, repairText } from "../src/repair-makers.mjs";

const none = { app: UNKNOWN, company: UNKNOWN, type: "process", source: UNKNOWN, agent: UNKNOWN, session: UNKNOWN };
const folder = { ...none, type: "session scratch", agent: "other tool", session: "other tool" };
const proc = (name, rule = "no-rule-process") => ({ act: "end", subject: "process", target: `41 (${name})`, rule, why: "w", maker: none, done: true, freedMb: 3 });
const dir = (target, rule) => ({ act: "remove", subject: "folder", target, rule, why: "w", maker: folder, done: true, freedBytes: 10 });
const line = (act, at = "2026-12-30T06:20:00.000Z") => `${JSON.stringify({ at, act })}\n`;

const PROCS = ["monit", "bash", "postgres", "1Password", "IPNExtension", "limactl", "ssh", "ssh-agent"];
const FOLDERS = [
	["/private/tmp/sb", "private-tmp-folders"],
	["/var/folders/ab/xyz/T/cdp-9f3", "no-rule-folder"],
	["/private/tmp/ofc", "temp-clones"],
	["/private/tmp/hk/of", "temp-clones"],
	["/private/tmp/rv8628/eng", "temp-clones"],
	["/private/tmp/ofe-r", "temp-clones"],
	["/private/tmp/oss8628r/eng", "temp-clones"],
];

test("every temp folder kind and old process name resolves to a known app", () => {
	for (const [path, rule] of FOLDERS) assert.notEqual(makerOf({ subject: "folder", path, rule }, { source: () => UNKNOWN }).app, UNKNOWN, path);
	for (const name of PROCS) assert.notEqual(makerOf({ subject: "process", command: name, rule: "no-rule-process" }).app, UNKNOWN, name);
});

test("the repair names each unknown act in the four logs, leaves a named act alone and a second run changes no byte", () => {
	const d = mkdtempSync(join(tmpdir(), "repair-makers-"));
	const named = { ...proc("bash"), maker: { ...none, app: "Bash", company: "GNU Project" } };
	const old = (n) => PROCS.map((p) => line(proc(p), `2026-12-30T06:2${n}:00.000Z`)).join("") + FOLDERS.map(([p, r]) => line(dir(p, r))).join("");
	const files = { "engine.log.1": old(0), "engine.log": old(1) + line(named), "rust.log.1": old(2), "rust.log": `{"self":{"x":1}}\nnot json\n${old(3)}${line({ ...proc("bash"), done: false })}` };
	for (const [f, t] of Object.entries(files)) writeFileSync(join(d, f), t);
	assert.equal(repairMakers(d), 4);
	for (const f of Object.keys(files)) {
		const out = readFileSync(join(d, f), "utf8");
		for (const l of out.split("\n").filter(Boolean)) {
			let a;
			try {
				a = JSON.parse(l).act;
			} catch {}
			if (a?.done && a.maker.app === UNKNOWN) assert.fail(`${f}: ${l}`);
		}
		const lines = out.split("\n");
		const orig = files[f].split("\n");
		assert.equal(lines.length, orig.length);
		lines.forEach((l, i) => {
			const [x, y] = [orig[i], l].map((t) => { try { const r = JSON.parse(t); if (r.act) delete r.act.maker; return JSON.stringify(r); } catch { return t; } });
			assert.equal(y, x);
		});
	}
	const out = readFileSync(join(d, "engine.log"), "utf8");
	assert.ok(out.includes(line(named)));
	assert.ok(readFileSync(join(d, "rust.log"), "utf8").includes('{"self":{"x":1}}\nnot json\n'));
	assert.ok(readFileSync(join(d, "rust.log"), "utf8").endsWith(line({ ...proc("bash"), done: false })));
	const first = Object.keys(files).map((f) => readFileSync(join(d, f), "utf8"));
	assert.equal(repairMakers(d), 0);
	assert.deepEqual(Object.keys(files).map((f) => readFileSync(join(d, f), "utf8")), first);
});

test("an act no rule names stays as it was", () => {
	const t = line(proc("mystery-thing"));
	assert.equal(repairText(t), t);
});
