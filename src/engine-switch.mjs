/**
 * src/engine-switch.mjs — the `engine` setting: which engine cleans, "node" or "rust" (default "rust").
 *
 * Every release ships both engines. Both read `engine` in `settings.json` again at the moment of each act, under one
 * lease (`act.lease` in the settings folder, made with an exclusive create and holding the process id of its holder),
 * and act only when the setting names them. The switch writes the setting under the same lease, so it waits for the act
 * in progress, and once it returns the other engine starts no act. Two acts never overlap, also during a switch. The
 * switch changes no other key of `settings.json` and touches no log, no day record and no alert hour.
 * The Rust engine (rust/src/engineswitch.rs) follows the same lease and the same file.
 */

import { DEFAULT_ENGINE, LEASE_FILE, LEASE_STALE_MS, engineNamed, readSetting, touchLease, withEngineLease, writeSettings } from "./settings.mjs";

export { LEASE_FILE, LEASE_STALE_MS, touchLease, withEngineLease };
export { DEFAULT_ENGINE };
export const ENGINES = ["node", "rust"];
/** Whether the Rust loop calls its acts: the folder removal, and the end and hold of a process (rust/src/clean.rs). */
const RUST_ACTS_WIRED = true;
/** The engine named in `settings.json` of `dir`: the default "rust" when the file or the key is missing; "node" for the value "node" or any other value. */
export const readEngine = (dir) => engineNamed(readSetting(dir, "engine"));

/**
 * Sets `engine` to `name` in `settings.json` of `dir`, keeping every other key, under the lease (so no act is in
 * progress when it takes effect). Gives `{ engine, changed }`; throws for a name that is not an engine or a settings
 * file that is not JSON (it is never overwritten).
 */
export async function setEngine(dir, name, opts) {
	if (!ENGINES.includes(name)) throw new Error(`engine takes ${ENGINES.join(" or ")}`);
	if (name === "rust" && !(opts?.rustActsWired ?? RUST_ACTS_WIRED)) throw new Error("the Rust engine cannot clean yet (its loop calls no act), so the engine stays as it is");
	let before;
	await writeSettings(dir, (o) => {
		before = engineNamed(o.engine);
		o.engine = name;
	}, opts);
	return { engine: name, changed: before !== name };
}
