import { readProcesses as processList } from "../../../src/proc.mjs";
import { alone, signalAndWait } from "../plant.mjs";

// A paused bulk run is resumed once the Mac is cool; a paused one that holds a never-touch process stays paused.
export default {
	marks: { bulk: "^planted-bulk-", neverTouch: "^planted-bulk-keep" },
	// The engine paused both: the pause records name the stopped processes.
	ctx: async () => ({ memHot: false, cpuHot: false, paused: (await processList()).filter((p) => /planted-bulk-/.test(p.command ?? "") && p.stat.startsWith("T")).map((p) => ({ pid: p.pid, startKey: p.startKey })) }),
	async plant() {
		const finished = alone("planted-bulk-finished");
		const keep = alone("planted-bulk-keep");
		for (const { pid } of [finished, keep]) await signalAndWait(pid, "SIGSTOP", true);
		return { finished, keep };
	},
};
