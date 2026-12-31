// `node ops/outside-check.mjs [--dir <settings folder>] [--hours <n>] [--no-write]`: measures 11 scorecard numbers for the
// Rust engine from outside (src/outside-check.mjs holds it), adds one `outside` line for each to results.jsonl and prints
// the Node, Rust and outside value of each. Exits 1 when one is false.
import { homedir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { closeSync, openSync, readFileSync, rmSync, writeSync } from "node:fs";
import { outsideCheck } from "../src/outside-check.mjs";

/** A scheduled run that finds a lock younger than this is skipped; an older lock is a dead run's. */
export const MAX_RUN_MS = 45 * 60_000;
export const lockFile = (dir) => join(dir, "outside-check.lock");

/** The scheduled run (src/outside-check-job.mjs): `{ status }` is "skipped" under a fresh lock, "failed" when it threw, else "done". */
export async function scheduled({ dir, hours = 24, now = Date.now, check = outsideCheck }) {
	let held = null;
	try {
		held = Number(readFileSync(lockFile(dir), "utf8"));
	} catch {
		/* no lock */
	}
	if (held !== null && now() - held < MAX_RUN_MS) return { status: "skipped" };
	try {
		const fd = openSync(lockFile(dir), "w");
		writeSync(fd, String(now()));
		closeSync(fd);
		const r = await check({ dir, hours, now: now() });
		return { status: "done", lines: r.lines };
	} catch (e) {
		return { status: "failed", error: String(e?.message ?? e) };
	} finally {
		rmSync(lockFile(dir), { force: true });
	}
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
	const arg = (name, fallback) => {
		const i = process.argv.indexOf(`--${name}`);
		return i > 0 ? process.argv[i + 1] : fallback;
	};
	if (process.argv.includes("--scheduled")) {
		const r = await scheduled({ dir: arg("dir", join(homedir(), ".swarmjanitor")), hours: Number(arg("hours", 24)) });
		console.log(JSON.stringify({ at: new Date().toISOString(), status: r.status, ...(r.error ? { error: r.error } : { lines: r.lines?.length, ok: r.lines?.filter((l) => l.ok).length }) }));
		process.exit(r.status === "failed" ? 1 : 0);
	}
	const { lines } = await outsideCheck({ dir: arg("dir", join(homedir(), ".swarmjanitor")), hours: Number(arg("hours", 24)), write: !process.argv.includes("--no-write") });
	for (const l of lines) console.log(`${l.ok ? "ok   " : "FAIL "}${l.case}: node ${JSON.stringify(l.node)}, rust ${JSON.stringify(l.rust)}, outside ${JSON.stringify(l.outside)} (${l.reason})`);
	process.exit(lines.every((l) => l.ok) ? 0 : 1);
}
