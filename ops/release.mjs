// What an installed copy runs or builds, by engine. The release itself is made by Shipsheet (.github/workflows/release.yml). The one
// list of files that make no release is .shipsheet/not-shipped: Shipsheet reads it, and this file derives from it, so nothing here
// names a path of its own. A file not in that list is installed. `swarmjanitor update` (src/setup.mjs) restarts the Node engine
// for an installed file that is not only a Rust build input, and builds and restarts the Rust engine only when its tree changed
// (the list of those is src/rust-inputs.mjs).
import { readFileSync } from "node:fs";
import { isRustInput } from "../src/rust-inputs.mjs";

const esc = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
// The glob Shipsheet reads: `*` stays in a folder, `**` crosses folders.
const glob = (p) => new RegExp("^" + p.split("**").map((a) => a.split("*").map(esc).join("[^/]*")).join(".*") + "$");

/** The rules for the text of a not-shipped list (one glob a line; blank lines and # lines are skipped). */
export function releaseRules(text) {
	const globs = text.split(/\r?\n/).map((l) => l.trim()).filter((l) => l && !l.startsWith("#")).map(glob);
	const installed = (p) => p !== "" && !globs.some((re) => re.test(p));
	// An embedded json file of src/ is read by Node too, so a change to it restarts the Node engine as well as the Rust build.
	const node = (p) => installed(p) && (!isRustInput(p) || p.startsWith("src/"));
	return { INSTALLED: { test: installed }, NODE_ENGINE: { test: node }, RUST_ENGINE: { test: isRustInput } };
}

// Read on first use. When the list cannot be read, every path counts as installed, so the update restarts the engine rather than miss a change.
let rules;
const current = () => {
	if (!rules) {
		try { rules = releaseRules(readFileSync(new URL("../.shipsheet/not-shipped", import.meta.url), "utf8")); }
		catch { return releaseRules(""); }
	}
	return rules;
};
export const NODE_ENGINE = { test: (p) => current().NODE_ENGINE.test(p) };
export const RUST_ENGINE = { test: isRustInput };
export const INSTALLED = { test: (p) => current().INSTALLED.test(p) };
