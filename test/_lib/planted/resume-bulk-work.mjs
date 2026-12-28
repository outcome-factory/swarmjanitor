import { readProcesses as processList } from "../../../src/proc.mjs";
import { alone, signalAndWait } from "../plant.mjs";

// A paused bulk run is resumed once the Mac is cool; a paused one that holds a never-touch process stays paused.
let held = [];
export default {
	marks: { bulk: "^planted-bulk-", neverTouch: "^planted-bulk-keep" },
	// The engine paused both: the pause records name the two stopped processes, read by their own ids.
	ctx: () => ({ memHot: false, cpuHot: false, paused: held }),
	async plant() {
		const finished = alone("planted-bulk-finished");
		const keep = alone("planted-bulk-keep");
		for (const { pid } of [finished, keep]) await signalAndWait(pid, "SIGSTOP", true);
		const procs = await processList();
		held = [finished, keep].map(({ pid }) => procs.find((p) => p.pid === pid)).filter(Boolean).map((p) => ({ pid: p.pid, startKey: p.startKey }));
		return { finished, keep };
	},
};
