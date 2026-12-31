/**
 * src/finds-finished-job.mjs — runs the check "finds-finished" (ops/finds-finished.mjs) by itself, once an hour, so
 * results.jsonl gets its lines without a person starting it. It acts on a git checkout of the engine (the dev Mac) unless settings.json holds `"findsFinished": false`; `swarmjanitor setup` loads the job and the engine keeps it loaded at each start. With no setting it is on when the
 * engine runs from a git checkout that holds the check; a Mac that is not a checkout runs no part of it; `false` turns it off.
 *
 * The job plants its own pairs (never a real item), writes through src/results.mjs, runs at the lowest priority
 * (Nice 15, background, low-priority disk) and is a separate process, so the engine's pass is not slowed and its memory
 * is not counted. A run that finds another run still going is skipped; a run that fails or goes over its time cap writes no line.
 */

import { existsSync } from "node:fs";
import { join } from "node:path";
import { jobElsewhere, jobLoaded, jobPrint, labelPlistPath, readJob, settingsDir, startJob } from "./platform/darwin.mjs";
import { readResults } from "./results.mjs";
import { readSetting } from "./settings.mjs";

export const FINDS_FINISHED_LABEL = "dev.swarmjanitor.finds-finished";
const logFileOf = (dir) => join(dir, "finds-finished.log");
const script = (root) => join(root, "ops", "finds-finished.mjs");
const xml = (s) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

/** True when `root` is a git checkout that holds the check: only such a Mac runs it. */
export const isCheckout = (root) => existsSync(join(root, ".git")) && existsSync(script(root));

/**
 * The `findsFinished` setting of settings folder `dir`: null when off, `{ error }` when not usable, else `{}`.
 * With no setting, the check is on exactly when `root` is a git checkout that holds ops/finds-finished.mjs; `false` turns it off.
 */
export function findsFinishedConfig(dir, root) {
	const c = readSetting(dir, "findsFinished");
	if (c === undefined) return root !== undefined && isCheckout(root) ? {} : null;
	if (c === false) return null;
	return c === true ? {} : { error: "findsFinished: must be true or false" };
}

/** The launchd agent: a run at load and every hour, at the lowest priority. */
export function findsFinishedPlist({ checkout, node, logFile }) {
	return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key><string>${FINDS_FINISHED_LABEL}</string>
	<key>ProgramArguments</key>
	<array><string>${xml(node)}</string><string>${xml(script(checkout))}</string><string>--scheduled</string></array>
	<key>RunAtLoad</key><true/>
	<key>StartInterval</key><integer>3600</integer>
	<key>Nice</key><integer>15</integer>
	<key>ProcessType</key><string>Background</string>
	<key>LowPriorityIO</key><true/>
	<key>StandardOutPath</key><string>${xml(logFile)}</string>
	<key>StandardErrorPath</key><string>${xml(logFile)}</string>
</dict>
</plist>
`;
}

/** Writes and loads the job for the copy at `root`. `{ changed }`, `{ reloaded }`, `{}` when all is right, or `{ error }`. */
export async function ensureFindsFinishedJob({ home, root, config, nodePath = process.execPath, launchctl, uid }) {
	if (config.error) return { error: config.error };
	if (!existsSync(script(root))) return { error: "the installed copy has no ops/finds-finished.mjs: the check needs a git checkout" };
	const text = findsFinishedPlist({ checkout: root, node: nodePath, logFile: logFileOf(settingsDir(home)) });
	const opts = { launchctl, uid };
	const file = labelPlistPath(home, FINDS_FINISHED_LABEL);
	const old = readJob(file);
	const loaded = jobLoaded({ label: FINDS_FINISHED_LABEL, ...opts });
	// A loaded job of this label that came from another place (a test's folder, another checkout) is wrong: load the real one again.
	if (old === text && loaded && !jobElsewhere({ label: FINDS_FINISHED_LABEL, file, program: script(root), ...opts })) return {};
	const problem = await startJob({ file, text, old, label: FINDS_FINISHED_LABEL, ...opts });
	if (problem) return { error: `${FINDS_FINISHED_LABEL}: ${problem}` };
	return old === text ? { reloaded: true } : { changed: true };
}

export const STALE_MS = 2 * 3600_000;

/**
 * The alarm text when the job's last exit is not 0, or its newest "finds-finished" line of results.jsonl is over 2 hours old; null when all is well
 * (or when the job reports no exit, or no line was ever written).
 */
export function findsFinishedAlarm({ dir, launchctl, uid, now = Date.now() }) {
	const said = jobPrint({ label: FINDS_FINISHED_LABEL, launchctl, uid });
	const code = said?.match(/last exit code = (\d+)/)?.[1];
	if (code !== undefined && code !== "0") return `${FINDS_FINISHED_LABEL}: its last run exited with ${code}`;
	const last = readResults(dir).filter((r) => r?.check === "finds-finished" && r?.engine === "node").map((r) => Date.parse(r.at)).filter(Number.isFinite);
	if (last.length && now - Math.max(...last) > STALE_MS) return `${FINDS_FINISHED_LABEL}: its newest result is ${Math.round((now - Math.max(...last)) / 3600_000)} hours old`;
	return null;
}
