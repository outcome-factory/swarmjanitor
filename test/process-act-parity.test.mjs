/**
 * The Node engine ends and holds the processes that rust/tests/process_act_port.rs plants for the Rust loop, and writes
 * the same act lines (`freedCpuPct` on each end and pause included) and the same day sums in report.json: both are pinned
 * by rust/tests/fixtures/process-act-expected.json.
 */
import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { realAct } from "../src/act.mjs";
import { createReport, reportFile } from "../src/report.mjs";

const WANT = JSON.parse(readFileSync(new URL("../rust/tests/fixtures/process-act-expected.json", import.meta.url), "utf8"));

test("Node ends and holds the same planted processes and writes the same act lines and day sums as the Rust loop", async () => {
	const dir = mkdtempSync(join(tmpdir(), "process-act-"));
	try {
		const lines = [];
		const report = createReport({ log: (l) => l.act && lines.push(l.act), dir, now: () => 1000 });
		// `a` is ended and `b` paused; `c` left the list before the act reached it. A stop takes a process out of the list.
		const list = [
			{ pid: 100, startKey: "a" },
			{ pid: 101, startKey: "b" },
		];
		const signals = [];
		const act = realAct({
			report,
			processes: async () => list.map((p) => ({ ...p })),
			kill: (pid, sig) => {
				signals.push([pid, sig]);
				if (sig === "SIGTERM" || sig === "SIGKILL") list.splice(0, list.length, ...list.filter((p) => p.pid !== pid));
			},
			alive: (pid) => list.some((p) => p.pid === pid),
			sleep: async () => {},
			footprint: async () => "PID COMMAND MEM\n100 helper-a 200M\n101 helper-b 50M\n",
		});
		await act({ act: "end", pid: 100, startKey: "a", command: "/opt/tools/helper-a", cpu: 5, verdict: { remove: "finished" } });
		await act({ act: "pause", pid: 101, startKey: "b", command: "/opt/tools/helper-b", cpu: 12.5, pause: "hot" });
		await act({ act: "end", pid: 102, startKey: "c", command: "/opt/tools/helper-c", cpu: 1, verdict: { remove: "finished" } });
		await report.stop();
		assert.deepEqual(lines, WANT.acts);
		assert.deepEqual(signals, [[100, "SIGTERM"], [101, "SIGSTOP"]]);
		assert.deepEqual(JSON.parse(readFileSync(reportFile(dir), "utf8")).acts, WANT.day);
	} finally {
		rmSync(dir, { recursive: true, force: true });
	}
});
