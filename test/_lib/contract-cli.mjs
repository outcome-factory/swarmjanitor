/**
 * test/_lib/contract-cli.mjs — the contract tests of the engine API (docs/api/openapi.json) as a command, so the Rust
 * tests run the same file the Node tests do.
 *
 *   node contract-cli.mjs plant <settings folder>       plants a status file, a history, a report and the engine logs
 *   node contract-cli.mjs check <socket> <folder>       runs runContract on the socket, then asks the same reads of the Node
 *                                                       engine (src/api.mjs) on the same folder and lists each field that differs
 *
 * It prints one JSON line `{ "faults": [...], "differences": [...] }` and exits 0 when both lists are empty.
 */

import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createApi } from "../../src/api.mjs";
import { reportFile } from "../../src/report.mjs";
import { createRegistry, plainKind } from "../../src/rules.mjs";
import { writeStatus } from "../../src/status.mjs";
import { get, runContract } from "./openapi.mjs";

const [command, a, b] = process.argv.slice(2);
const HOUR = 3_600_000;
const line = (at, o) => `${JSON.stringify({ at: new Date(at).toISOString(), ...o })}\n`;

/** A settings folder with what each read needs, with times just before now so every window holds them. */
function plant(dir) {
	mkdirSync(dir, { recursive: true });
	const row = (agent, session, kind, n) => ({ agent, session, kind, alive: session === "s-1" ? 1 : 0, counts: { clearable: n, backstop: 1, never: 0, kept: 2 }, bytes: { clearable: n * 1000, backstop: 5, never: 0, kept: 0 }, sized: { clearable: n, backstop: 1, never: 0, kept: 0 }, clearable: Array.from({ length: Math.min(n, 20) }, (_, i) => `/p/${kind}/${i}`), backstop: ["/p/b"], never: [], kept: ["/p/k1", "/p/k2"], reasons: ["its session is over"], why: { clearable: [0, null, 0] } });
	writeStatus(dir, [row("desktop", "s-1", "session-scratch", 3), row("desktop", "s-2", "worktrees", 25), row(null, null, "no-rule-folder", 1), row(null, null, "idle-tool-servers", 2)], new Date(Date.now() - 60_000));
	const now = Date.now();
	writeFileSync(join(dir, "history.jsonl"), line(now - 2 * HOUR, { loop: "slow", rules: { worktrees: { candidates: 5, goes: 2 }, temp: { candidates: 3, goes: 0 } } }));
	writeFileSync(reportFile(dir), `${JSON.stringify({ dayFrom: Date.UTC(2026, 11, 24), acts: { worktrees: { count: 2, freedBytes: 1000, freedMb: 0 } }, alertedAt: null, memAlertedAt: null })}\n`);
	const maker = { app: "Some Editor", company: "Some Company", type: "editor", source: "git", agent: "desktop", session: "s-2" };
	const remove = (target, bytes) => ({ act: "remove", subject: "folder", target, rule: "worktrees", done: true, freedBytes: bytes, maker });
	const end = (target, mb) => ({ act: "end", subject: "process", target, rule: "idle-tool-servers", done: true, freedMb: mb, freedCpuPct: 1.5, maker });
	// The Node engine's own log: acts, a disk reading each hour, self lines, a spell, an alert and a relief line.
	let node = "";
	node += line(now - 5 * HOUR, { disk: { lowestBytes: 90e9 } });
	node += line(now - 4.5 * HOUR, { act: remove("/old/a", 4000) });
	node += line(now - 4 * HOUR, { disk: { lowestBytes: 85e9 } });
	node += line(now - 3.5 * HOUR, { act: remove("/old/b", 6000) });
	node += line(now - 3.2 * HOUR, { act: remove("/old/b", 6000) });
	node += line(now - 3 * HOUR, { disk: { lowestBytes: 80e9 } });
	node += line(now - 2.9 * HOUR, { act: end("101 (node server.js)", 200) });
	node += line(now - 2.8 * HOUR, { act: end("101 (node server.js)", 200) });
	node += line(now - 2.5 * HOUR, { act: end("102 (other.js)", 50) });
	node += line(now - 2.4 * HOUR, { relief: "respawning", name: "other.js" });
	node += line(now - 2 * HOUR, { act: { act: "pause", subject: "process", target: "103", rule: "pause-bulk-work", done: true, maker } });
	node += line(now - 1.5 * HOUR, { memorySpell: { start: new Date(now - 1.6 * HOUR).toISOString(), end: new Date(now - 1.5 * HOUR).toISOString() } });
	node += line(now - 1 * HOUR, { alert: "free disk stays low" });
	node += line(now - 0.9 * HOUR, { self: { rssMb: 40, peakMb: 44, cpuPct: 0.5 } });
	writeFileSync(join(dir, "engine.log"), node);
	// The Rust engine's own log: its acts, a spell the Node log has too, and its own lines.
	let rust = "";
	rust += line(now - 0.8 * HOUR, { engine: "rust", act: remove("/new/c", 9000) });
	rust += line(now - 0.7 * HOUR, { engine: "rust", act: end("201 (rust-side.js)", 70) });
	rust += line(now - 0.6 * HOUR, { engine: "rust", memorySpell: { start: new Date(now - 1.6 * HOUR + 500).toISOString(), end: new Date(now - 1.5 * HOUR + 500).toISOString() } });
	rust += line(now - 0.5 * HOUR, { engine: "rust", cpuSpell: { start: new Date(now - 0.55 * HOUR).toISOString(), end: new Date(now - 0.5 * HOUR).toISOString() } });
	rust += line(now - 0.4 * HOUR, { engine: "rust", self: { rssMb: 3.1, peakMb: 3.4, cpuPct: 0.02 } });
	rust += line(now - 0.3 * HOUR, { engine: "rust", event: "walk", candidates: 4 });
	writeFileSync(join(dir, "rust.log"), rust);
}

const strip = (v, skip) => {
	if (Array.isArray(v)) return v.map((x) => strip(x, skip));
	if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).filter(([k]) => !skip.includes(k)).map(([k, x]) => [k, strip(x, skip)]));
	return v;
};

/** Each field that differs between the two engines' answers for the reads whose numbers come from the planted files. */
async function differences(socket, dir) {
	// The Node engine's kinds come from the rule files; the Rust engine keeps a list of them, which this compares.
	const registry = createRegistry({ log() {} });
	await registry.load?.();
	const mine = createApi({ dir, state: () => ({}), kindOf: (rule) => plainKind(registry.current(), rule) });
	const out = [];
	const same = ["/v1/space", "/v1/space?by=kind", "/v1/space?by=session", "/v1/items", "/v1/items?group=backstop", "/v1/items?group=kept&limit=2", "/v1/plan", "/v1/counts", "/v1/scorecard", "/v1/help", "/v1/history", "/v1/history?by=maker", "/v1/totals"];
	for (const path of same) {
		const [route, query = ""] = path.split("?");
		const theirs = (await get(socket, path)).body;
		const ours = mine.answer(route, new URLSearchParams(query)).body;
		const skip = ["at", "cursor", "apiVersion", ...(route === "/v1/scorecard" || route === "/v1/help" ? ["from", "to"] : [])];
		const x = JSON.stringify(strip(ours, skip));
		const y = JSON.stringify(strip(theirs, skip));
		if (x !== y) out.push(`${path}: node ${x.slice(0, 600)} / other ${y.slice(0, 600)}`);
	}
	return out;
}

if (command === "plant") plant(a);
else if (command === "check") {
	const faults = await runContract({ socket: a });
	const diff = await differences(a, b);
	console.log(JSON.stringify({ faults, differences: diff }));
	process.exitCode = faults.length || diff.length ? 1 : 0;
} else {
	console.error("plant <folder> | check <socket> <folder>");
	process.exitCode = 2;
}
