import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";
import { LINEAR_URL, MAX_FILED_PER_PASS, marker, pass, plist } from "../ops/error-tickets.mjs";
import { PLACES, errorClass } from "../src/metrics.mjs";

const NOW = Date.parse("2026-01-10T12:00:00Z");
const ago = (min) => new Date(NOW - min * 60_000).toISOString();

/** A fake PostHog and Linear: `rows` is what the HogQL query returns, `titles` the tickets that exist. */
function fakes({ rows, titles = [], failCreate = false }) {
	const created = [];
	const calls = [];
	const fetchImpl = async (url, init) => {
		const body = JSON.parse(init.body);
		calls.push({ url, auth: init.headers.authorization, body });
		const json = (data, status = 200) => ({ ok: status < 400, status, json: async () => data });
		if (url !== LINEAR_URL) return json({ columns: ["c", "first"], results: rows });
		const q = body.query;
		if (q.includes("issueCreate")) {
			if (failCreate) return json({ errors: [{ message: "no" }] });
			created.push(body.variables.i);
			titles.push(body.variables.i.title);
			return json({ data: { issueCreate: { success: true, issue: { identifier: `T-${created.length}` } } } });
		}
		if (q.includes("issue(id")) {
			return json({
				data: {
					issue: {
						id: "parent-id",
						team: { id: "team-id", states: { nodes: [{ id: "later", position: 2 }, { id: "todo", position: 1 }] } },
						labels: { nodes: [{ id: "repo-label" }, { id: "stream-label" }] },
					},
				},
			});
		}
		return json({ data: { issues: { nodes: titles.map((t) => (typeof t === 'string' ? { title: t } : t)), pageInfo: { hasNextPage: false, endCursor: null } } } });
	};
	return { fetchImpl, created, calls, titles };
}

const run = (f, extra = {}) => pass({ posthogKey: "ph-test", linearKey: "ln-test", parent: "P-1", fetchImpl: f.fetchImpl, now: () => NOW, ...extra });

test("each new class opens one ticket under the parent, with its team, labels and first not-started state", async () => {
	const f = fakes({ rows: [["probe:ENOENT", ago(120)], ["slow-loop:TypeError", ago(5)]] });
	const r = await run(f);
	assert.deepEqual(r, { classes: 2, ticketed: 0, filed: ["T-1", "T-2"], failed: 0, unticketedOverHour: 0 });
	assert.deepEqual(
		f.created.map((i) => i.title),
		[`Fix the Swarm Janitor error ${marker("probe:ENOENT")}`, `Fix the Swarm Janitor error ${marker("slow-loop:TypeError")}`],
	);
	for (const i of f.created) {
		assert.equal(i.parentId, "parent-id");
		assert.equal(i.teamId, "team-id");
		assert.equal(i.stateId, "todo");
		assert.deepEqual(i.labelIds, ["repo-label", "stream-label"]);
	}
});

test("a class already ticketed, in any state, is not filed again; a second pass files nothing", async () => {
	const f = fakes({ rows: [["probe:ENOENT", ago(120)], ["verdict:Error", ago(90)]], titles: [`Fix the Swarm Janitor error ${marker("probe:ENOENT")}`] });
	const first = await run(f);
	assert.deepEqual(first.filed, ["T-1"]);
	assert.equal(first.ticketed, 1);
	const second = await run(f);
	assert.deepEqual(second, { classes: 2, ticketed: 2, filed: [], failed: 0, unticketedOverHour: 0 });
	assert.equal(f.created.length, 1);
});

test("only the <place>:<kind> shape is filed: a path, a message or another product's value never reaches a ticket", async () => {
	const rows = [["/Users/alice/code/secret", ago(200)], ["probe", ago(200)], [null, ago(200)], ["web:ENOENT", ago(200)], ["probe:EN OENT", ago(200)]];
	const f = fakes({ rows });
	const r = await run(f);
	assert.deepEqual(r, { classes: 0, ticketed: 0, filed: [], failed: 0, unticketedOverHour: 0 });
	assert.equal(f.created.length, 0);
});

test("every class errorClass can make is filed", async () => {
	const rows = [];
	for (const place of [...PLACES, "nowhere"]) for (const e of [{ code: "ENOENT" }, { code: "ERR_INVALID_ARG_TYPE" }, new TypeError("x"), {}]) rows.push([errorClass(place, e), ago(10)]);
	const unique = [...new Map(rows.map((r) => [r[0], r])).values()];
	const f = fakes({ rows: unique });
	for (let i = 0; i < Math.ceil(unique.length / MAX_FILED_PER_PASS); i++) await run(f);
	assert.equal(f.created.length, unique.length);
});

test("the proof's count: a class over an hour old with no ticket after the pass", async () => {
	const f = fakes({ rows: [["probe:ENOENT", ago(61)], ["probe:EPERM", ago(30)]], failCreate: true });
	const r = await run(f);
	assert.equal(r.failed, 2);
	assert.equal(r.unticketedOverHour, 1);
	const dry = await run(fakes({ rows: [["probe:ENOENT", ago(61)]] }), { dryRun: true });
	assert.deepEqual(dry, { classes: 1, ticketed: 0, filed: [], failed: 0, unticketedOverHour: 1 });
});

test("each key goes only to its own host, and the ticket text holds neither", async () => {
	const f = fakes({ rows: [["probe:ENOENT", ago(120)]] });
	await run(f);
	for (const c of f.calls) assert.equal(c.auth, c.url === LINEAR_URL ? "ln-test" : "Bearer ph-test");
	assert.doesNotMatch(JSON.stringify(f.created), /ph-test|ln-test/);
});

test("the launchd agent runs a pass at load and every hour, and holds no key", () => {
	const p = plist({ checkout: "/opt/sj", node: "/usr/bin/node", parent: "P-1", posthogKeyRef: "op://Vault/Item/read key", linearKeyFile: "/opt/keys/linear", logFile: "/tmp/sj.log" });
	assert.match(p, /<key>StartInterval<\/key><integer>3600<\/integer>/);
	assert.match(p, /<key>RunAtLoad<\/key><true\/>/);
	assert.match(p, /run --parent 'P-1' --posthog-key-ref 'op:\/\/Vault\/Item\/read key' --linear-key-file '\/opt\/keys\/linear'/);
	assert.doesNotMatch(p, /lin_api_|phx_|ph-test|ln-test/);
});

test("the PostHog query asks for fresh results: a cached answer can be an hour old and miss a new class", async () => {
	const f = fakes({ rows: [] });
	await run(f);
	const [q] = f.calls.filter((c) => c.url !== LINEAR_URL);
	assert.equal(q.body.refresh, "force_blocking");
});

test("install --env gives the agent one variable its login shell needs to reach the key store; it is left out when not given", () => {
	const base = { checkout: "/opt/sj", node: "/usr/bin/node", parent: "P-1", posthogKeyRef: "op://V/I/k", linearKeyFile: "/opt/keys/linear", logFile: "/tmp/sj.log" };
	const p = plist({ ...base, env: "KEYS_UNLOCK=1" });
	assert.match(p, /<key>EnvironmentVariables<\/key><dict><key>KEYS_UNLOCK<\/key><string>1<\/string><\/dict>/);
	assert.doesNotMatch(plist(base), /EnvironmentVariables/);
	assert.throws(() => plist({ ...base, env: "no equals" }), /NAME=value/);
});

test("a class whose only ticket was completed before it was last seen is filed again and counted; an open ticket still covers", async () => {
	const t = (cls, completedAt) => ({ title: `Fix the Swarm Janitor error ${marker(cls)}`, completedAt });
	const rows = [["probe:ENOENT", ago(500), ago(10)], ["verdict:Error", ago(500), ago(10)], ["slow-loop:TypeError", ago(500), ago(300)]];
	const titles = [t("probe:ENOENT", ago(100)), t("verdict:Error", null), t("slow-loop:TypeError", ago(100))];
	const dry = await run(fakes({ rows, titles: [...titles] }), { dryRun: true });
	assert.equal(dry.unticketedOverHour, 1);
	const f = fakes({ rows, titles: [...titles] });
	const r = await run(f);
	assert.deepEqual(r.filed, ["T-1"]);
	assert.equal(f.created[0].title, `Fix the Swarm Janitor error ${marker("probe:ENOENT")}`);
	assert.deepEqual((await run(f)).filed, []);
});

test("a pass files at most the cap of 50 fresh classes, and an E-code that is no errno name is never filed", async () => {
	const names = Object.keys((await import("node:os")).constants.errno).slice(0, 50);
	const real = names.map((n) => [`probe:${n}`, ago(120)]);
	const forged = Array.from({ length: 50 }, (_, i) => [`probe:EZQ${String.fromCharCode(65 + (i % 26))}${String.fromCharCode(65 + Math.floor(i / 26))}`, ago(120)]);
	const f = fakes({ rows: [...forged, ...real] });
	const r = await run(f);
	assert.equal(f.created.length, MAX_FILED_PER_PASS);
	assert.equal(r.filed.length, MAX_FILED_PER_PASS);
	assert.equal(r.classes, real.length);
	assert.ok(f.created.every((i) => !/EZQ/.test(i.title)));
});

test("one dropped connection or 5xx from PostHog or Linear is retried, so the pass does not fail with PassFailed", async () => {
	const f = fakes({ rows: [["error-tickets:EACCES", ago(120)]] });
	const inner = f.fetchImpl;
	let flaky = 0;
	f.fetchImpl = async (url, init) => {
		if (url !== LINEAR_URL && flaky++ === 0) throw new TypeError("fetch failed");
		if (url === LINEAR_URL && JSON.parse(init.body).query.includes("issues(") && flaky++ === 2) return { ok: false, status: 502, json: async () => ({}) };
		return inner(url, init);
	};
	const r = await run(f, { sleep: async () => {} });
	assert.equal(r.failed, 0);
	assert.equal(f.created.length, 1);
});

test("a Linear mutation is never retried after a 5xx: it may have made the ticket", async () => {
	const f = fakes({ rows: [["error-tickets:EACCES", ago(120)]] });
	const inner = f.fetchImpl;
	let creates = 0;
	f.fetchImpl = async (url, init) => {
		if (url === LINEAR_URL && JSON.parse(init.body).query.includes("issueCreate")) {
			creates++;
			return { ok: false, status: 502, json: async () => ({}) };
		}
		return inner(url, init);
	};
	const r = await run(f, { sleep: async () => {} });
	assert.equal(creates, 1);
	assert.equal(r.failed, 1);
});

test("a call that keeps failing still fails the pass after 3 tries", async () => {
	let n = 0;
	const fetchImpl = async () => {
		n++;
		throw new TypeError("fetch failed");
	};
	await assert.rejects(pass({ posthogKey: "k", linearKey: "l", parent: "P-1", fetchImpl, sleep: async () => {} }), /fetch failed/);
	assert.equal(n, 3);
});

test("a made-up ERR_ class files no ticket, a listed one does", async () => {
	const f = fakes({ rows: [["probe:ERR_JUNK_1", ago(200)], ["probe:ERR_INVALID_ARG_TYPE", ago(200)]] });
	const r = await run(f);
	assert.deepEqual(r.filed, ["T-1"]);
	assert.equal(f.created[0].title, `Fix the Swarm Janitor error ${marker("probe:ERR_INVALID_ARG_TYPE")}`);
});

test("a ticket read that ends on page 20 with a next page throws", async () => {
	const inner = fakes({ rows: [["probe:ENOENT", ago(200)]] });
	const fetchImpl = async (url, init) => {
		const q = JSON.parse(init.body).query;
		if (url === LINEAR_URL && q.includes("includeArchived")) return { ok: true, status: 200, json: async () => ({ data: { issues: { nodes: [], pageInfo: { hasNextPage: true, endCursor: "c" } } } }) };
		return inner.fetchImpl(url, init);
	};
	await assert.rejects(run({ fetchImpl }), /cut/);
});

test("a Linear rate limit (HTTP 400, RATELIMITED) is retried, so the pass does not fail with PassFailed", async () => {
	const f = fakes({ rows: [["error-tickets:EACCES", ago(120)]] });
	const inner = f.fetchImpl;
	let limited = 0;
	f.fetchImpl = async (url, init) => {
		if (url === LINEAR_URL && limited++ < 2) return { ok: false, status: 400, json: async () => ({ errors: [{ message: "rate limited", extensions: { code: "RATELIMITED" } }] }) };
		return inner(url, init);
	};
	const r = await run(f, { sleep: async () => {} });
	assert.equal(r.failed, 0);
	assert.equal(f.created.length, 1);
});
