// Logs and anonymous metrics: the engine logs each loop run, verdict change and error with its class; the metrics
// count those lines and send only allowlisted fields, never a path, name or message.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { releaseVersion } from "../src/daemon.mjs";
import { createEngine } from "../src/engine.mjs";
import { COMMON, EVENTS, KEY, clean, createMetrics, errorClass, metricsOn, setMetrics } from "../src/metrics.mjs";

const BIN = fileURLToPath(new URL("../bin/swarmjanitor.mjs", import.meta.url));
const DOC = readFileSync(new URL("../docs/telemetry.md", import.meta.url), "utf8");
const PRIVATE = "/Users/alice/code/secret-repo";

/** Every event sent, from a metrics object on a fake clock and a fake network. */
function rig() {
	let t = 0;
	const posts = [];
	const fetchImpl = async (url, init) => {
		posts.push({ url, body: JSON.parse(init.body) });
		return { ok: true };
	};
	const dir = mkdtempSync(join(tmpdir(), "metrics-"));
	const m = createMetrics({ dir, on: true, version: "0.0.0", fetchImpl, now: () => t });
	return { m, posts, dir, advance: (ms) => (t += ms), events: () => posts.flatMap((p) => p.body.batch) };
}

/** Each event: only fields the allowlist names, each passing its check, and the common ones. */
function assertAllowed(e) {
	const allowed = EVENTS[e.event];
	assert.ok(allowed, `unknown event ${e.event}`);
	for (const [k, v] of Object.entries(e.properties)) {
		if (Object.hasOwn(COMMON, k)) assert.equal(v, COMMON[k]);
		else assert.ok(Object.hasOwn(allowed, k) && allowed[k](v), `${e.event}.${k} = ${JSON.stringify(v)} is not allowed`);
	}
	assert.deepEqual(Object.keys(e).sort(), ["distinct_id", "event", "properties", "timestamp"]);
}

test("error-class: a code, else a standard name, else Error; an unknown place is engine; never the message", () => {
	assert.equal(errorClass("slow-loop", Object.assign(new Error(`open ${PRIVATE}`), { code: "ENOENT" })), "slow-loop:ENOENT");
	assert.equal(errorClass("fast-loop", new TypeError("x is undefined")), "fast-loop:TypeError");
	assert.equal(errorClass("verdict", Object.assign(new Error("y"), { code: "ERR_INVALID_ARG_TYPE" })), "verdict:ERR_INVALID_ARG_TYPE");
	assert.equal(errorClass("guard-spotlight", "a string"), "guard-spotlight:Error");
	assert.equal(errorClass("guard-fseventsd", Object.assign(new Error("z"), { name: PRIVATE, code: PRIVATE })), "guard-fseventsd:Error");
	assert.equal(errorClass(PRIVATE, new Error("w")), "engine:Error");
});

test("engine-logs: each loop run ends in one line with its reason and time; a verdict change and an error carry their reading and class", async () => {
	let t = 0;
	const lines = [];
	let reading = { pressure: "normal", cpuPct: 10, freePct: 50 };
	const engine = createEngine({
		now: () => t,
		sample: () => reading,
		processes: async () => [],
		onFast: async () => ({ processes: 3 }),
		onSlow: async () => {
			throw Object.assign(new Error(`cannot read ${PRIVATE}`), { code: "EACCES" });
		},
		log: (o) => lines.push(o),
	});
	engine.tick();
	await engine.settled();
	reading = { pressure: "critical", cpuPct: 10, freePct: 5 };
	t += 1000;
	engine.tick();
	await engine.settled();
	assert.deepEqual(lines.find((l) => l.loop === "fast" && l.reason === "every-30s"), { loop: "fast", reason: "every-30s", processes: 3, ms: 0 });
	assert.deepEqual(lines.filter((l) => l.verdict), [
		{ verdict: "cool", was: null, memory: "normal", cpuPct: 10 },
		{ verdict: "hot", was: "cool", memory: "critical", cpuPct: 10 },
	]);
	const err = lines.find((l) => l.loop === "slow");
	assert.equal(err.reason, "disk-low");
	assert.equal(err.class, "slow-loop:EACCES");
});

test("allowlist: every event sent holds only listed fields, whatever the log lines carry", async () => {
	const { m, posts, advance, events } = rig();
	const lines = [
		{ start: 4242, probe: 99 },
		{ loop: "fast", reason: "memory", processes: 12, ms: 40, command: PRIVATE },
		{ loop: "slow", reason: "disk-low", candidates: 9, cached: 2, checked: 7, goes: 3, ms: 2500, path: PRIVATE },
		{ loop: "slow", reason: "every-15min", paused: "fseventsd", mb: 300, ms: 1 },
		{ verdict: "hot", was: "cool", memory: "warn", cpuPct: 91 },
		{ verdict: "cool", was: "hot", memory: "normal", cpuPct: 20 },
		{ action: "fseventsd-restart", result: "restarted", beforeMb: 250, afterMb: 20 },
		{ action: "fseventsd-restart", result: "failed: 1", beforeMb: 250 },
		{ guard: "spotlight", folders: 4, added: [PRIVATE, `${PRIVATE}2`], result: "added" },
		{ self: { rssMb: 60, heapMb: 9, cpuPct: 1, peakMb: 71 } },
		{ loop: "slow", reason: "session-end", ms: 3, error: `cannot read ${PRIVATE}`, class: "slow-loop:EACCES" },
		{ loop: "slow", reason: "session-end", ms: 3, error: "again", class: "slow-loop:EACCES" },
		{ guard: "spotlight", error: PRIVATE, class: PRIVATE },
	];
	for (const l of lines) m.see(l);
	advance(60_000);
	m.tick();
	await m.sent();
	advance(60 * 60_000);
	m.tick();
	await m.sent();
	const sent = events();
	assert.deepEqual(sent.map((e) => e.event), ["engine_started", "$exception", "usage_hourly"]);
	for (const e of sent) assertAllowed(e);
	assert.ok(!JSON.stringify(posts).includes("alice"), "a private path left the machine");
	const usage = sent.at(-1).properties;
	assert.deepEqual(
		{ ...usage, ...COMMON },
		{
			...COMMON,
			version: "0.0.0",
			minutes: 61,
			fast_runs: 1,
			fast_ms_max: 40,
			slow_runs: 4,
			slow_ms_max: 2500,
			slow_ms_total: 2507,
			slow_paused: 1,
			acts_known: 0,
			acts_unknown: 0,
			candidates: 9,
			checked: 7,
			goes: 3,
			hot_changes: 1,
			cool_changes: 1,
			fseventsd_restarts: 1,
			fseventsd_restart_fails: 1,
			spotlight_checks: 1,
			spotlight_adds: 2,
			spotlight_add_fails: 0,
			errors: 3,
			rss_mb_peak: 71,
			runs: 5,
			hot_spells_ended: 1,
			agents_run: 0,
			fleet_size_max: 12,
			gb_freed: 0,
			new_install: true,
			diag_schema: 1,
		},
	);
	const ex = sent[1].properties;
	assert.equal(ex.$exception_fingerprint, "slow-loop:EACCES");
	assert.deepEqual(ex.$exception_list, [{ type: "slow-loop:EACCES", value: "slow-loop:EACCES", mechanism: { handled: true, synthetic: true } }]);
	assert.equal(posts[0].url, "https://us.i.posthog.com/batch/");
	assert.equal(posts[0].body.api_key, KEY);
	assert.match(sent[0].distinct_id, /^[0-9a-f-]{36}$/);
	assert.ok(sent.every((e) => e.distinct_id === sent[0].distinct_id));
});

test("allowlist: clean drops unknown events, unlisted fields and bad values", () => {
	assert.equal(clean("path_seen", { path: PRIVATE }), null);
	assert.deepEqual(clean("engine_started", { version: PRIVATE, probe: "yes", extra: 1 }), {});
	assert.deepEqual(clean("$exception", { error_class: "slow-loop:EACCES jane", place: "home", $exception_list: [{ type: PRIVATE, value: PRIVATE }] }), {});
	assert.deepEqual(clean("usage_hourly", { goes: -1, errors: 1.5, minutes: 60 }), { minutes: 60 });
});

test("rate: one error class goes once a hour, however often it repeats", async () => {
	const { m, advance, events } = rig();
	for (let i = 0; i < 100; i++) m.see({ error: "x", class: "probe:Exited" });
	advance(60_000);
	m.tick();
	await m.sent();
	assert.equal(events().filter((e) => e.event === "$exception").length, 1);
	advance(60 * 60_000);
	m.see({ error: "x", class: "probe:Exited" });
	m.tick();
	await m.sent();
	assert.equal(events().filter((e) => e.event === "$exception").length, 2);
});

test("off: nothing is counted or sent, and the network is never called", async () => {
	const dir = mkdtempSync(join(tmpdir(), "off-"));
	assert.equal(metricsOn(dir), false);
	let called = 0;
	const m = createMetrics({ dir, version: "0.0.0", fetchImpl: async () => called++, now: () => 1e12 });
	m.see({ error: "x", class: "probe:Exited" });
	m.tick();
	await m.flush();
	assert.equal(called, 0);
	setMetrics(dir, true);
	assert.equal(metricsOn(dir), true);
	assert.equal(metricsOn(dir, { SWARMJANITOR_METRICS: "off" }), false);
});

test("a send that fails is dropped and never throws", async () => {
	const dir = mkdtempSync(join(tmpdir(), "fail-"));
	const m = createMetrics({ dir, on: true, version: "0.0.0", fetchImpl: async () => Promise.reject(new Error("offline")), now: () => 0 });
	m.see({ start: 1, probe: null });
	await m.flush();
});

test("send-by-curl: a send with no stand-in goes out by a curl run, and the engine's own fetch never runs", async (t) => {
	const seen = [];
	const server = createServer((req, res) => {
		let body = "";
		req.on("data", (d) => (body += d));
		req.on("end", () => {
			seen.push({ method: req.method, url: req.url, body: JSON.parse(body) });
			res.end("{}");
		});
	});
	await new Promise((r) => server.listen(0, "127.0.0.1", r));
	t.after(() => server.close());
	// The engine's own fetch loads the HTTP client and TLS into the engine, which then holds tens of MB for good.
	const fetched = t.mock.method(globalThis, "fetch", async () => ({ ok: true }));
	const m = createMetrics({ dir: mkdtempSync(join(tmpdir(), "curl-")), on: true, version: "0.0.0", endpoint: `http://127.0.0.1:${server.address().port}/batch/` });
	m.see({ start: 1, probe: null });
	await m.flush();
	assert.equal(fetched.mock.callCount(), 0, "the engine's own fetch ran");
	assert.deepEqual(seen.map((r) => [r.method, r.url, r.body.api_key, r.body.batch.map((e) => e.event)]), [["POST", "/batch/", KEY, ["engine_started", "usage_hourly"]]]);
});

test("docs: docs/telemetry.md lists every event and field of EVENTS, and no other", () => {
	for (const [event, fields] of Object.entries(EVENTS)) {
		const at = DOC.indexOf(`#### \`${event}\``);
		assert.ok(at >= 0, `docs miss ${event}`);
		const next = DOC.indexOf("\n### ", at + 1);
		const nextEvent = DOC.indexOf("\n#### ", at + 1);
		const ends = [next, nextEvent].filter((i) => i > 0);
		const part = DOC.slice(at, ends.length ? Math.min(...ends) : undefined);
		const listed = [...part.matchAll(/^\| `([^`]+)` \|/gm)].map((x) => x[1]);
		assert.deepEqual(listed.sort(), Object.keys(fields).sort(), event);
	}
	const common = DOC.slice(DOC.indexOf("#### Properties on every event"), DOC.indexOf("#### `engine_started`"));
	assert.deepEqual([...common.matchAll(/^\| `([^`]+)` \|/gm)].map((x) => x[1]).sort(), Object.keys(COMMON).sort());
});

test("cli-metrics: on, off and status, and off deletes the install id", () => {
	const home = mkdtempSync(join(tmpdir(), "home-"));
	const env = { ...process.env, HOME: home };
	const run = (...a) => spawnSync(process.execPath, [BIN, "metrics", ...a], { encoding: "utf8", env });
	assert.match(run().stdout, /^Metrics are off/);
	assert.match(run("on").stdout, /^Metrics are on/);
	assert.equal(readFileSync(join(home, ".swarmjanitor", "metrics"), "utf8"), "on\n");
	assert.match(run("off").stdout, /^Metrics are off/);
	assert.equal(existsSync(join(home, ".swarmjanitor", "metrics-id")), false);
	assert.equal(run("maybe").status, 64);
});

test("docs: docs/rust.md holds rules, never a dated result", () => {
	const lines = readFileSync(new URL("../docs/rust.md", import.meta.url), "utf8").split("\n");
	const bad = lines.filter((l) => /^Measured on/.test(l) || (/^#{1,6} /.test(l) && /\(\d{4}-\d{2}-\d{2}\)|\b\d{4}-\d{2}-\d{2}\b/.test(l)));
	assert.deepEqual(bad, [], "results go on the ticket, not in docs/rust.md");
});

test("stop: the counts of an engine that stops after 10 minutes are sent, each listed field and no other", async () => {
	const { m, advance, events } = rig();
	m.see({ loop: "fast", reason: "x", processes: 120, ms: 4, command: PRIVATE });
	m.see({ loop: "fast", reason: "x", processes: 80, ms: 4 });
	m.see({ loop: "slow", reason: "x", ms: 4 });
	m.see({ verdict: "hot", was: "cool", memory: "warn", cpuPct: 1 });
	m.see({ verdict: "cool", was: "hot", memory: "normal", cpuPct: 1 });
	m.see({ act: { done: true, maker: "x" } });
	advance(10 * 60_000);
	m.tick();
	assert.deepEqual(events(), [], "sent before the hour");
	await m.flush();
	const [usage, ...rest] = events();
	assert.deepEqual(rest, []);
	assert.equal(usage.event, "usage_hourly");
	assertAllowed(usage);
	assert.deepEqual(Object.keys(usage.properties).sort(), [...Object.keys(EVENTS.usage_hourly), ...Object.keys(COMMON)].sort(), "a number is missing or unlisted");
	const { new_install, diag_schema, minutes, runs, hot_spells_ended, agents_run, fleet_size_max } = usage.properties;
	assert.deepEqual({ new_install, diag_schema, minutes, runs, hot_spells_ended, agents_run, fleet_size_max }, { new_install: true, diag_schema: 1, minutes: 10, runs: 3, hot_spells_ended: 1, agents_run: 1, fleet_size_max: 120 });
	// The next send counts only what came after this one.
	await m.flush();
	const next = events().at(-1).properties;
	assert.deepEqual([next.runs, next.hot_spells_ended, next.agents_run, next.fleet_size_max], [0, 0, 0, 0]);
});

test("new install: an id made more than a day ago is not new", async () => {
	const { m, dir, advance, events } = rig();
	await m.flush();
	advance(statSync(join(dir, "metrics-id")).mtimeMs + 25 * 60 * 60_000);
	await m.flush();
	assert.equal(events().at(-1).properties.new_install, false);
});

test("version: a checkout gives the newest release its code holds, and a folder with none gives null", () => {
	const root = mkdtempSync(join(tmpdir(), "release-"));
	assert.equal(releaseVersion(root), null);
	const git = (...a) => assert.equal(spawnSync("git", ["-C", root, "-c", "user.name=t", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false", ...a]).status, 0, a.join(" "));
	git("init", "-q");
	git("commit", "-q", "--allow-empty", "-m", "a");
	assert.equal(releaseVersion(root), null);
	git("tag", "v0.1.9");
	git("tag", "v0.1.10");
	git("commit", "-q", "--allow-empty", "-m", "b");
	git("tag", "v0.1.11");
	assert.equal(releaseVersion(root), "0.1.11");
	git("checkout", "-q", "HEAD~1");
	assert.equal(releaseVersion(root), "0.1.10");
});

test("fault: a fault event holds only its listed fields, a class and its place, and never a message, path or name", async () => {
	const { m, posts, advance, events } = rig();
	const hostile = { path: PRIVATE, message: `cannot read ${PRIVATE}`, name: "jane", stack: PRIVATE, command: PRIVATE };
	m.see({ error: `cannot read ${PRIVATE}`, class: "slow-loop:EACCES", ...hostile });
	m.see({ error: PRIVATE, class: `slow-loop:${PRIVATE}`, ...hostile });
	m.see({ error: PRIVATE, class: PRIVATE });
	m.see({ error: PRIVATE });
	advance(60_000);
	m.tick();
	await m.sent();
	const faults = events().filter((e) => e.event === "$exception");
	assert.equal(faults.length, 1, "only the line with a well-formed class is a fault event");
	const f = faults[0].properties;
	assert.deepEqual(Object.keys(f).sort(), [...Object.keys(EVENTS.$exception), ...Object.keys(COMMON)].sort(), "a field outside the list");
	assert.equal(f.error_class, "slow-loop:EACCES");
	assert.equal(f.place, "slow-loop");
	assert.match(f.error_class, /^[a-z-]+:[A-Za-z0-9_]+$/);
	for (const word of ["alice", "secret-repo", "jane", "cannot read", "/Users"]) assert.ok(!JSON.stringify(posts).includes(word), `${word} left the machine`);
	// clean refuses a field outside the list and any message, path or name in a listed one.
	assert.deepEqual(clean("$exception", { version: "1.0.0", error_class: "probe:Exited", place: "probe", message: PRIVATE, path: PRIVATE }), { version: "1.0.0", error_class: "probe:Exited", place: "probe" });
	assert.deepEqual(clean("$exception", { error_class: `probe:${PRIVATE}`, place: PRIVATE }), {});
});

test("docs: the telemetry page lists the fault event and diag_schema", () => {
	assert.ok(DOC.includes("#### `$exception`"), "the fault event is not listed");
	const usage = DOC.slice(DOC.indexOf("#### `usage_hourly`"), DOC.indexOf("#### `$exception`"));
	assert.match(usage, /^\| `diag_schema` \| `1`/m);
	assert.equal(EVENTS.usage_hourly.diag_schema(1), true);
	assert.equal(EVENTS.usage_hourly.diag_schema(2), false);
});

test("gb_freed: the bytes of done removals go out as whole gigabytes, rounded down, and 0 with none", async () => {
	const GIB = 1024 ** 3;
	const { m, events } = rig();
	m.see({ act: { act: "remove", done: true, maker: "x", freedBytes: 2.6 * GIB, target: PRIVATE } });
	m.see({ act: { act: "remove", done: true, maker: "x", freedBytes: 1.6 * GIB } });
	m.see({ act: { act: "remove", done: false, refused: "x", freedBytes: 50 * GIB } });
	m.see({ act: { act: "end", done: true, freedMb: 9000 } });
	await m.flush();
	assert.equal(events().at(-1).properties.gb_freed, 4);
	assert.ok(!JSON.stringify(events()).includes(PRIVATE));
	await m.flush();
	assert.equal(events().at(-1).properties.gb_freed, 0);
});
