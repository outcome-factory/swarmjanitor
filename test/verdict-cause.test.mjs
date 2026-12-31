// The cause beside the verdict: memory, processor or both while hot, empty while cool; the verdict file stays one word.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { test } from "node:test";
import { MARKS, createEngine } from "../src/engine.mjs";

const cool = { pressure: "normal", cpuPct: 10, freePct: 50 };
const mem = { ...cool, pressure: "critical" };
const cpu = { ...cool, cpuPct: 95 };
const both = { ...mem, cpuPct: 95 };

test("each cause is published while hot and cleared when cool", async () => {
	let t = 0;
	let reading = cool;
	const seen = [];
	const engine = createEngine({
		now: () => t,
		sample: () => reading,
		processes: async () => [],
		onFast: async () => {},
		onSlow: async () => {},
		onVerdict: (verdict, cause) => seen.push([verdict, cause]),
	});
	const run = async (seconds, r) => {
		reading = r;
		for (let i = 0; i < seconds; i++) {
			t += MARKS.tickMs;
			engine.tick();
			await engine.settled();
		}
	};
	await run(3, cool);
	await run(3, mem);
	// The processor is hot only after a minute over the mark; memory stays hot meanwhile, so the cause turns to both.
	await run(61, both);
	await run(3, mem);
	await run(61, cpu);
	await run(3, cool);
	const changes = seen.filter((s, i) => i === 0 || s.join() !== seen[i - 1].join());
	assert.deepEqual(changes, [["cool", null], ["hot", "memory"], ["hot", "both"], ["hot", "memory"], ["cool", null], ["hot", "processor"], ["cool", null]]);
});
