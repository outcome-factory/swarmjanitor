/**
 * src/permission-boxes.mjs — counts the macOS permission boxes shown for Swarm Janitor. It reads the system's own window
 * list (CoreGraphics, through osascript) and never answers or touches a box. A box is a window of the system's
 * notification process whose title names a Swarm Janitor program. A list that cannot be read gives `null`, never 0.
 */

import { execFileSync } from "node:child_process";

const BOX_OWNER = "UserNotificationCenter";
const OURS = /swarm\s?janitor/i;

const SCRIPT = `ObjC.import("CoreGraphics");
const list = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo(1, 0)));
JSON.stringify(list.map((w) => ({ owner: w.kCGWindowOwnerName || "", name: w.kCGWindowName || "" })));`;

/** The boxes in a window list `[{ owner, name }]`; `null` when it is no list. */
export function countBoxes(windows) {
	if (!Array.isArray(windows)) return null;
	return windows.filter((w) => w?.owner === BOX_OWNER && OURS.test(String(w.name ?? ""))).length;
}

// A test never starts the real window list (test/_lib/hermetic-env.mjs): it injects `run`.
const osascript = () => {
	if (process.env.SWARMJANITOR_NO_REAL_BOXES === "1") throw new Error("the real window list is refused under a test");
	return listWindows();
};
const listWindows = () => execFileSync("/usr/bin/osascript", ["-l", "JavaScript", "-e", SCRIPT], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], timeout: 20_000 });

/** The number of boxes on screen now, or `null` when the window list cannot be read. */
export function readBoxes({ run = osascript } = {}) {
	try {
		return countBoxes(JSON.parse(run()));
	} catch {
		return null;
	}
}
