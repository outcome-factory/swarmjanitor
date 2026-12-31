/**
 * src/outside-check-job.mjs — runs the check "outside" (ops/outside-check.mjs) by itself, once an hour and after each
 * update, so results.jsonl gets one fresh line for each of the 11 numbers without a person starting it. Like the
 * finds-finished job it acts on a git checkout of the engine (the dev Mac) unless settings.json holds
 * `"outsideCheck": false`; `swarmjanitor setup` loads the job and the engine keeps it loaded at each start.
 *
 * The job is a separate process at the lowest priority (Nice 15, background, low-priority disk), so the engine's pass is
 * not slowed and its memory is not counted. It only reads (the log, `ps`, `footprint`, `du`) and writes through
 * src/results.mjs; it never ends or removes anything. A run that finds another run still going is skipped.
 */

import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { jobElsewhere, jobLoaded, jobPrint, kickstart, labelPlistPath, readJob, settingsDir, startJob } from "./platform/darwin.mjs";
import { readResults } from "./results.mjs";
import { readSetting } from "./settings.mjs";
import { writeText } from "./state-file.mjs";

export const OUTSIDE_CHECK_LABEL = "dev.swarmjanitor.outside-check";
const logFileOf = (dir) => join(dir, "outside-check.log");
const commitFileOf = (dir) => join(dir, "outside-check.commit");
const script = (root) => join(root, "ops", "outside-check.mjs");
const xml = (s) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

/** True when `root` is a git checkout that holds the check: only such a Mac runs it. */
const isCheckout = (root) => existsSync(join(root, ".git")) && existsSync(script(root));

/** The `outsideCheck` setting: null when off, `{ error }` when not usable, else `{}`. With no setting it is on exactly on a checkout. */
export function outsideCheckConfig(dir, root) {
	const c = readSetting(dir, "outsideCheck");
	if (c === undefined) return root !== undefined && isCheckout(root) ? {} : null;
	if (c === false) return null;
	return c === true ? {} : { error: "outsideCheck: must be true or false" };
}

/** The launchd agent: a run at load and every hour, at the lowest priority. */
export function outsideCheckPlist({ checkout, node, logFile }) {
	return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key><string>${OUTSIDE_CHECK_LABEL}</string>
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

/**
 * Writes and loads the job for the copy at `root`; when `commit` differs from the one the last start saw (an update), runs it
 * at once. `{ changed }`, `{ reloaded }`, `{ ran }`, `{}` when all is right, or `{ error }`.
 */
export async function ensureOutsideCheckJob({ home, root, config, commit = null, nodePath = process.execPath, launchctl, uid }) {
	if (config.error) return { error: config.error };
	if (!existsSync(script(root))) return { error: "the installed copy has no ops/outside-check.mjs: the check needs a git checkout" };
	const dir = settingsDir(home);
	const text = outsideCheckPlist({ checkout: root, node: nodePath, logFile: logFileOf(dir) });
	const opts = { launchctl, uid };
	const file = labelPlistPath(home, OUTSIDE_CHECK_LABEL);
	const old = readJob(file);
	const loaded = jobLoaded({ label: OUTSIDE_CHECK_LABEL, ...opts });
	let result = {};
	// A loaded job of this label that came from another place (a test's folder, another checkout) is wrong: load the real one again.
	if (!(old === text && loaded && !jobElsewhere({ label: OUTSIDE_CHECK_LABEL, file, program: script(root), ...opts }))) {
		const problem = await startJob({ file, text, old, label: OUTSIDE_CHECK_LABEL, ...opts });
		if (problem) return { error: `${OUTSIDE_CHECK_LABEL}: ${problem}` };
		result = old === text ? { reloaded: true } : { changed: true };
	}
	if (commit) {
		let seen = null;
		try {
			seen = readFileSync(commitFileOf(dir), "utf8").trim();
		} catch {
			/* first start */
		}
		if (seen !== commit) {
			try {
				// A job just loaded already ran at load; an update of a loaded job runs it now.
				if (!result.changed && !result.reloaded) {
					kickstart(OUTSIDE_CHECK_LABEL, { launchctl, uid });
					result = { ...result, ran: true };
				}
				writeText(commitFileOf(dir), `${commit}\n`);
			} catch (e) {
				return { ...result, error: `${OUTSIDE_CHECK_LABEL}: ${String(e?.message ?? e)}` };
			}
		}
	}
	return result;
}

const STALE_MS = 3 * 3600_000;

/**
 * The alarm text when the job's last exit is not 0, or its newest "outside" line of results.jsonl is over 3 hours old; null
 * when all is well (or when the job reports no exit and no line was ever written).
 */
export function outsideCheckAlarm({ dir, launchctl, uid, now = Date.now() }) {
	const said = jobPrint({ label: OUTSIDE_CHECK_LABEL, launchctl, uid });
	const code = said?.match(/last exit code = (\d+)/)?.[1];
	if (code !== undefined && code !== "0") return `${OUTSIDE_CHECK_LABEL}: its last run exited with ${code}`;
	const last = readResults(dir).filter((r) => r?.check === "outside" && r?.engine === "rust").map((r) => Date.parse(r.at)).filter(Number.isFinite);
	if (last.length && now - Math.max(...last) > STALE_MS) return `${OUTSIDE_CHECK_LABEL}: its newest result is ${Math.round((now - Math.max(...last)) / 3600_000)} hours old`;
	return null;
}
