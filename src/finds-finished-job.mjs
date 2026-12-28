/**
 * src/finds-finished-job.mjs — runs the check "finds-finished" (ops/finds-finished.mjs) by itself, once an hour, so
 * results.jsonl gets its lines without a person starting it. It acts only on a Mac whose settings.json holds
 * `"findsFinished": true` (the maintainer's dev Mac); `swarmjanitor setup` loads the job and the engine's own setup run keeps it.
 *
 * The job plants its own pairs (never a real item), writes through src/results.mjs, runs at the lowest priority
 * (Nice 15, background, low-priority disk) and is a separate process, so the engine's pass is not slowed and its memory
 * is not counted. A run that finds another run still going is skipped; a run that fails or goes over its time cap writes no line.
 */

import { existsSync } from "node:fs";
import { join } from "node:path";
import { jobLoaded, labelPlistPath, readJob, settingsDir, startJob } from "./platform/darwin.mjs";
import { readSetting } from "./settings.mjs";

export const FINDS_FINISHED_LABEL = "dev.swarmjanitor.finds-finished";
export const logFileOf = (dir) => join(dir, "finds-finished.log");
const script = (root) => join(root, "ops", "finds-finished.mjs");
const xml = (s) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

/** The `findsFinished` setting of settings folder `dir`: null when off, `{ error }` when not usable, else `{}`. */
export function findsFinishedConfig(dir) {
	const c = readSetting(dir, "findsFinished");
	if (c === undefined || c === false) return null;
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
	if (old === text && loaded) return {};
	const problem = await startJob({ file, text, old, label: FINDS_FINISHED_LABEL, ...opts });
	if (problem) return { error: `${FINDS_FINISHED_LABEL}: ${problem}` };
	return old === text ? { reloaded: true } : { changed: true };
}
