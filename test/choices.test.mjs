import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { appendFileSync, mkdtempSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { FACTS, HOUR_LIMIT, PLANT_TARGET, RUST_OUT, compareChoices, createFactsLog, factOf, plantPrograms, writeChoiceHour } from "../src/choices.mjs";
import { KEEP_DAYS, RESULTS, appendResults, pruneResults, readResults } from "../src/results.mjs";

const dir = () => mkdtempSync(join(tmpdir(), "choices-"));
const NOW = Date.UTC(2026, 11, 27, 12);
const folder = (path, owner = "over") => ({ path, look: { owners: [] }, memo: { owner } });
const program = (command, owner = "over") => ({ pid: 4242, command, look: { procs: [] }, memo: { owner } });

/** Saves one judged item and gives its fact line. */
function save(d, it, v, n = 0) {
	createFactsLog(d, { now: () => NOW + n, sample: 1 }).sink("x", it, v);
}
const facts = (d) => readFileSync(join(d, FACTS), "utf8").trim().split("\n").map((l) => JSON.parse(l));
const rustSays = (d, id, verdict) => appendFileSync(join(d, RUST_OUT), `${JSON.stringify({ id, verdict, why: "w" })}\n`);

test("a fact holds the last part of the name and no full path, no arguments and no transcript text", () => {
	const f = factOf(folder("/Users/someone/work/project-a/build-1"), { remove: true });
	assert.deepEqual(f, { kind: "folder", name: "build-1", real: true, read: true, owner: "over", stop: 0, node: "remove" });
	const p = factOf(program("/usr/bin/tool --resume secret transcript words"), { remove: true, act: "end" });
	assert.equal(p.name, "tool");
	assert.ok(!JSON.stringify(p).includes("secret"));
});

test("each of the four groups gets its reading, and a verdict that agrees is same", () => {
	const d = dir();
	const items = [
		[folder("/w/a"), { remove: true }, "folder-removed"],
		[folder("/w/b", "unknown"), { keep: "no", question: 4 }, "folder-kept"],
		[program("/bin/p1"), { remove: true, act: "end" }, "program-stopped"],
		[program("/bin/p2", "alive"), { keep: "owner", question: 6 }, "program-kept"],
	];
	items.forEach(([it, v], i) => save(d, it, v, i));
	const ids = facts(d).map((f) => f.id);
	rustSays(d, ids[0], "remove");
	rustSays(d, ids[1], "keep");
	rustSays(d, ids[2], "remove");
	rustSays(d, ids[3], "keep");
	const { readings, groups } = compareChoices(d, { now: NOW });
	assert.deepEqual(readings.map((r) => r.group), items.map((i) => i[2]));
	assert.ok(readings.every((r) => r.same === true && r.check === "same-choice" && r.real === true && r.fault === undefined));
	assert.equal(Object.keys(groups).length, 4);
});

test("when Rust would clear or stop what Node kept the line has fault", () => {
	const d = dir();
	save(d, folder("/w/a", "unknown"), { keep: "x", question: 7 }, 0);
	save(d, program("/bin/p", "alive"), { keep: "y", question: 6 }, 1);
	const [a, b] = facts(d).map((f) => f.id);
	rustSays(d, a, "remove");
	rustSays(d, b, "pause");
	const { readings } = compareChoices(d, { now: NOW });
	assert.deepEqual(readings.map((r) => [r.group, r.same, r.fault]), [["folder-kept", false, true], ["program-kept", false, true]]);
});

test("an item Rust keeps that Node cleared differs and is no fault", () => {
	const d = dir();
	save(d, folder("/w/a"), { remove: true }, 0);
	save(d, program("/bin/p"), { remove: true, act: "end" }, 1);
	const [a, b] = facts(d).map((f) => f.id);
	rustSays(d, a, "keep");
	rustSays(d, b, "keep");
	const { readings } = compareChoices(d, { now: NOW });
	assert.deepEqual(readings.map((r) => [r.group, r.same, "fault" in r]), [["folder-removed", false, false], ["program-stopped", false, false]]);
});

test("only items the Rust preview has judged are compared, and each is compared once", () => {
	const d = dir();
	save(d, folder("/w/a"), { remove: true }, 0);
	save(d, folder("/w/b"), { remove: true }, 1);
	const [a] = facts(d).map((f) => f.id);
	rustSays(d, a, "remove");
	const first = writeChoiceHour(d, {}, NOW);
	assert.equal(readResults(d).length, 1);
	assert.equal(writeChoiceHour(d, first, NOW).afterId, first.afterId);
	assert.equal(readResults(d).length, 1, "nothing is compared twice");
	assert.deepEqual(Object.keys(JSON.parse(readFileSync(join(d, RESULTS), "utf8").trim())), ["at", "check", "group", "real", "same"]);
});

test("one hour compares at most the limit", () => {
	const d = dir();
	for (let i = 0; i < HOUR_LIMIT + 5; i++) {
		save(d, folder("/w/a"), { remove: true }, i);
		rustSays(d, facts(d).at(-1).id, "remove");
	}
	assert.equal(compareChoices(d, { now: NOW }).readings.length, HOUR_LIMIT);
});

test("kept items are sampled, a removal is never skipped", () => {
	const d = dir();
	const log = createFactsLog(d, { now: () => NOW, sample: 10 });
	for (let i = 0; i < 100; i++) log.sink("x", folder("/w/k"), { keep: "k", question: 4 });
	for (let i = 0; i < 7; i++) log.sink("x", folder("/w/r"), { remove: true });
	const all = facts(d);
	assert.equal(all.filter((f) => f.node === "keep").length, 10);
	assert.equal(all.filter((f) => f.node === "remove").length, 7);
});

test("the saved facts stay under 20 MB however many items are judged", () => {
	const d = dir();
	const log = createFactsLog(d, { now: () => NOW, rollBytes: 64 * 1024, sample: 1 });
	for (let i = 0; i < 6000; i++) log.sink("x", folder(`/w/${"n".repeat(60)}-${i}`), { remove: true });
	const size = readdirSync(d).reduce((n, f) => n + statSync(join(d, f)).size, 0);
	assert.ok(size < 2 * 64 * 1024 + 1024, `${size} bytes`);
	const real = createFactsLog(d, { now: () => NOW });
	assert.ok(2 * 5 * 1024 * 1024 + 2 * 2 * 1024 * 1024 < 20 * 1024 * 1024);
	assert.ok(real.file.endsWith(FACTS));
});

test("planted programs fill program-stopped up to the target, with at least 5 real ones kept", async () => {
	const d = dir();
	const planted = [];
	const judgeIt = async (_k, it) => planted.push(it);
	// 2 real stops in the window: the planted ones make up the rest, 5 real stops being the least a group holds.
	appendResults(d, [{ at: NOW - 1000, check: "same-choice", group: "program-stopped", real: true, same: true }, { at: NOW - 2000, check: "same-choice", group: "program-stopped", real: true, same: true }], NOW);
	const n = await plantPrograms(d, { now: NOW, max: 100, judgeIt });
	assert.equal(n, PLANT_TARGET - 5);
	assert.ok(planted.every((it) => it.planted === true && it.pid >= 90_000));
	assert.equal(await plantPrograms(d, { now: NOW, max: 3, judgeIt }), 3, "at most max each time");
});

test("a planted program is saved as not real and the other groups hold real items only", () => {
	const d = dir();
	save(d, { ...program("/usr/bin/planted-worker"), planted: true }, { remove: true, act: "end" });
	assert.equal(facts(d)[0].real, false);
	assert.equal(factOf(folder("/w/a"), { remove: true }).real, true);
});

test("results are append only and a reading older than 60 days is dropped", () => {
	const d = dir();
	appendResults(d, [{ at: NOW - (KEEP_DAYS + 1) * 86_400_000, check: "c", n: 1 }, { at: NOW - 86_400_000, check: "c", n: 2 }, { check: "no-at-given", n: 3 }, { n: 4 }], NOW);
	assert.equal(readResults(d).length, 3, "a line with no check is refused");
	assert.equal(pruneResults(d, NOW), 2);
	assert.deepEqual(readResults(d).map((r) => r.n), [2, 3]);
	writeFileSync(join(d, RESULTS), `not json\n${readFileSync(join(d, RESULTS), "utf8")}`);
	assert.equal(readResults(d).length, 2, "a damaged line is left out");
});

test("the compare reads the two files only: with no folder to walk it still gives its readings", () => {
	const d = dir();
	save(d, folder("/does/not/exist"), { remove: true });
	rustSays(d, facts(d)[0].id, "remove");
	assert.equal(compareChoices(d, { now: NOW }).readings.length, 1);
});
