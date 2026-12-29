// The hour line's two log checks (score and help) read each cleared folder or program against the later ones of its own kind only:
// the work grows with the log, not with its square. A live hour line spent 17 s of CPU in the score check and 11 s in the help check
// over a 17 MB log. The work is counted in the date reads each line costs, so no clock or machine speed enters the assert.
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { plainNumbers } from "../src/help-check.mjs";
import { scoreCheck } from "../src/score-check.mjs";

const NOW = Date.UTC(2026, 11, 24, 12, 0, 0);
const HOUR = 3_600_000;

// `n` cleared folders, a quarter of them cleared twice (they came back), and `n` ended programs, a third of them respawned.
function folder(n) {
	const dir = mkdtempSync(join(tmpdir(), "hour-cost-"));
	const lines = [];
	for (let i = 0; i < n; i++) {
		const at = (h) => new Date(NOW - h * HOUR).toISOString();
		const h = 1 + (i % 20);
		lines.push({ at: at(h), act: { done: true, act: "remove", rule: "temp", target: `/t/f${i}`, freedBytes: 1e6 } });
		if (i % 4 === 0) lines.push({ at: at(h - 0.5), act: { done: true, act: "remove", rule: "temp", target: `/t/f${i}`, freedBytes: 1e6 } });
		lines.push({ at: at(h), act: { done: true, act: "end", rule: "idle-tool-servers", subject: "process", target: `${i} (server-${i})`, freedMb: 10 } });
		if (i % 3 === 0) lines.push({ at: at(h - 0.01), relief: "respawning", name: `server-${i}` });
	}
	writeFileSync(join(dir, "engine.log"), `${lines.map((l) => JSON.stringify(l)).join("\n")}\n`);
	return dir;
}

function calls(owner, method, work) {
	const real = owner[method];
	let n = 0;
	owner[method] = function (...a) {
		n++;
		return real.apply(this, a);
	};
	try {
		work();
	} finally {
		owner[method] = real;
	}
	return n;
}

for (const [name, owner, method, run] of [
	["help check", Date, "parse", (dir) => plainNumbers(dir, NOW - 24 * HOUR, NOW)],
	["score check", Map.prototype, "get", (dir) => scoreCheck({ dir, hours: 24, now: NOW })],
]) {
	test(`the ${name} reads a log four times as long with about four times the work`, () => {
		const small = folder(300);
		const big = folder(1200);
		const a = calls(owner, method, () => run(small));
		const b = calls(owner, method, () => run(big));
		assert.ok(b / a < 6, `${a} calls for 300, ${b} for 1200: ${(b / a).toFixed(1)} times`);
	});
}

test("the help check still counts a folder that came back as no win, and a respawned program as none", () => {
	const dir = mkdtempSync(join(tmpdir(), "hour-cost-"));
	const at = (h) => new Date(NOW - h * HOUR).toISOString();
	const lines = [
		{ at: at(5), act: { done: true, act: "remove", rule: "temp", target: "/t/back", freedBytes: 4e6 } },
		{ at: at(4), act: { done: true, act: "remove", rule: "temp", target: "/t/back", freedBytes: 4e6 } },
		{ at: at(3), act: { done: true, act: "remove", rule: "temp", target: "/t/stay", freedBytes: 1e6 } },
		{ at: at(3), act: { done: true, act: "end", rule: "r", subject: "process", target: "9 (srv)", freedMb: 7 } },
		{ at: at(2.95), relief: "respawning", name: "srv" },
		{ at: at(3), act: { done: true, act: "end", rule: "r", subject: "process", target: "8 (ok)", freedMb: 3 } },
	];
	writeFileSync(join(dir, "engine.log"), `${lines.map((l) => JSON.stringify(l)).join("\n")}\n`);
	const n = plainNumbers(dir, NOW - 24 * HOUR, NOW);
	assert.equal(n.space, 5e6);
	assert.equal(n.memory, 3);
});
