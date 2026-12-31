// The release rule: each merge to main that changes what an installed copy runs is released at once; one that only
// changes words, tests or CI files is not. .github/workflows/release.yml calls this on every push to main, and the pull
// request run of ci calls it for the job `release due`, so the pull request shows beforehand whether its merge releases.
// `swarmjanitor update` installs only releases. Nothing waits for a schedule.
// The version comes from the newest release tag, and the files are compared with that tag, so two merges close together
// never repeat a version, and a later run covers what an earlier one missed.
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { isRustInput } from "../src/rust-inputs.mjs";

// What an installed copy runs or builds, by engine. Tests, words, pictures and CI files restart no engine. This is the one list:
// `swarmjanitor update` (src/setup.mjs) restarts the Node engine only for a change that matches NODE_ENGINE, and builds and
// restarts the Rust engine only when its tree (rust/ and the two json files) changed.
export const NODE_ENGINE = /^(?:src\/|bin\/|mac\/(?!Tests\/)|package\.json$|ops\/(?:error-tickets|finds-finished)\.mjs$)/;
// The Rust build inputs are the one list in src/rust-inputs.mjs (rust/ and the json files it compiles in with include_str!).
export const RUST_ENGINE = { test: isRustInput };
export const INSTALLED = { test: (p) => NODE_ENGINE.test(p) || isRustInput(p) };

/** The version after `last` (`v0.1.4` gives `v0.1.5`); the first one when there is none. */
export function nextVersion(last) {
	const m = last?.match(/^v(\d+)\.(\d+)\.(\d+)$/);
	return m ? `v${m[1]}.${m[2]}.${Number(m[3]) + 1}` : "v0.1.0";
}

/** The version to release now, or null: `last` is the newest release (null when there is none), `paths` what changed since it. */
export const releaseFor = ({ last, paths }) => (!last || paths.some((p) => INSTALLED.test(p)) ? nextVersion(last) : null);

/**
 * The version to release at HEAD of the repository `git` reads, or "" when none is due. The newest release tag and the
 * files changed since it decide, so a repeated run, an older commit than the last release or a change of words alone gives "".
 */
export function decide(git) {
	const last = git("tag", "-l", "v*.*.*", "--sort=-v:refname").split("\n")[0] || null;
	// An older commit than the last release (a late or repeated run) releases nothing.
	const ahead = !last || Number(git("rev-list", "--count", `${last}..HEAD`)) > 0;
	const paths = last ? git("diff", "--name-only", "--no-renames", "-z", last, "HEAD").split("\0").filter(Boolean) : [];
	return (ahead && releaseFor({ last, paths })) || "";
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
	console.log(decide((...args) => execFileSync("git", args, { encoding: "utf8" })));
}
