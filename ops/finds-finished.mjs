#!/usr/bin/env node
/**
 * ops/finds-finished.mjs — plants finished things of each kind, beside items that must be kept, runs the engine's own
 * pass over them and counts what it clears. One command, on demand on the dev Mac, so nobody waits for the hourly pass.
 *
 *   node ops/finds-finished.mjs [--count 100] [--settings <folder>]    (macOS: the planted pairs are real processes and folders)
 *
 * It plants with the pairs of test/_lib/planted/ (one finished item and one item to keep for each rule), taking the rules
 * in turn until `count` finished things have been planted, so each kind is planted about the same number of times.
 * It adds one line to results.jsonl through its one writer (src/results.mjs):
 *   { at, check: "finds-finished", engine: "node", cleared, missed }
 * `cleared` the finished things the pass took on, `missed` those it left. An item that must be kept and was lost adds
 * `fault: true`. The misses by kind go to the screen, never to the file. The command exits 1 on a lost item or on
 * misses above 5 percent of the finished things.
 */

import { homedir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { appendResult } from "../src/results.mjs";

export const MIN_COUNT = 100;
export const MISS_LIMIT = 0.05;

/**
 * Runs `check(rule)` (a planted pair through the engine: `{ finishedActed, keepStays }`) over `rules` in turn for `count`
 * finished things, and writes the one line. Gives `{ cleared, missed, lost, byKind, line, ok }`; `byKind` is the misses by rule name.
 */
export async function findsFinished({ rules, check, dir, count = MIN_COUNT, now = Date.now }) {
	let cleared = 0;
	let missed = 0;
	let lost = 0;
	const byKind = {};
	for (let i = 0; i < count && rules.length; i++) {
		const rule = rules[i % rules.length];
		let r;
		try {
			r = await check(rule);
		} catch {
			r = { finishedActed: false, keepStays: true };
		}
		if (r.finishedActed) cleared += 1;
		else {
			missed += 1;
			byKind[rule.name] = (byKind[rule.name] ?? 0) + 1;
		}
		if (!r.keepStays) lost += 1;
	}
	const line = { check: "finds-finished", engine: "node", cleared, missed, ...(lost ? { fault: true } : {}) };
	appendResult(dir, line, { now });
	const total = cleared + missed;
	return { cleared, missed, lost, byKind, line, ok: !lost && total > 0 && missed / total <= MISS_LIMIT };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
	const arg = (name, fallback) => {
		const i = process.argv.indexOf(`--${name}`);
		return i > 0 ? process.argv[i + 1] : fallback;
	};
	const count = Math.max(MIN_COUNT, Number(arg("count", MIN_COUNT)) || MIN_COUNT);
	const dir = arg("settings", join(homedir(), ".swarmjanitor"));
	const { JUDGE_KINDS } = await import("../src/judge.mjs");
	const { RULES_DIR, loadRules } = await import("../src/rules.mjs");
	const { checkRule } = await import("../test/_lib/planted.mjs");
	const { rules } = await loadRules(RULES_DIR, JUDGE_KINDS);
	const r = await findsFinished({ rules, count, dir, check: (rule) => checkRule(rule, { dir: RULES_DIR }) });
	console.log(JSON.stringify({ cleared: r.cleared, missed: r.missed, lost: r.lost, missedByKind: r.byKind }));
	process.exit(r.ok ? 0 : 1);
}
