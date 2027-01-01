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

/**
 * The version after `last` (`v0.1.4` gives `v0.1.5`); the first one when there is none. With `feature` true the middle
 * number counts up and the last one is 0 (`v0.1.4` gives `v0.2.0`). Every reader of a version (the update's newest-tag
 * sort, the engine's release read) orders the three numbers one by one, so `v0.2.0` is newer than `v0.1.204`.
 */
export function nextVersion(last, feature = false) {
	const m = last?.match(/^v(\d+)\.(\d+)\.(\d+)$/);
	if (!m) return "v0.1.0";
	return feature ? `v${m[1]}.${Number(m[2]) + 1}.0` : `v${m[1]}.${m[2]}.${Number(m[3]) + 1}`;
}

/** True when a pull request text holds the line `Kind: feature` (the kind each pull request names). */
export const isFeature = (body) => /^Kind:[ \t]*feature[ \t]*$/im.test(body || "");

/** The version to release now, or null: `last` is the newest release (null when there is none), `paths` what changed since it, `feature` whether a merge since it is a feature. */
export const releaseFor = ({ last, paths, feature = false }) => (!last || paths.some((p) => INSTALLED.test(p)) ? nextVersion(last, feature) : null);

/**
 * The version to release at HEAD of the repository `git` reads, or "" when none is due. The newest release tag and the
 * files changed since it decide, so a repeated run, an older commit than the last release or a change of words alone gives "".
 * `bodies(last)` lists the texts of the pull requests merged since `last`; one with `Kind: feature` raises the middle number.
 */
export function decide(git, bodies = () => []) {
	const last = git("tag", "-l", "v*.*.*", "--sort=-v:refname").split("\n")[0] || null;
	// An older commit than the last release (a late or repeated run) releases nothing.
	const ahead = !last || Number(git("rev-list", "--count", `${last}..HEAD`)) > 0;
	const paths = last ? git("diff", "--name-only", "--no-renames", "-z", last, "HEAD").split("\0").filter(Boolean) : [];
	const feature = Boolean(last) && ahead && paths.some((p) => INSTALLED.test(p)) && bodies(last).some(isFeature);
	return (ahead && releaseFor({ last, paths, feature })) || "";
}

/** The texts of the pull requests whose merge commits lie after `last`, read from GitHub (empty when it cannot be read). */
function pullBodies(git, last) {
	try {
		const repo = process.env.GITHUB_REPOSITORY;
		return git("rev-list", `${last}..HEAD`).split("\n").filter(Boolean).flatMap((sha) =>
			JSON.parse(execFileSync("gh", ["api", `repos/${repo}/commits/${sha}/pulls`, "--jq", "[.[].body]"], { encoding: "utf8" })));
	} catch {
		return [];
	}
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
	const git = (...args) => execFileSync("git", args, { encoding: "utf8" });
	console.log(decide(git, (last) => pullBodies(git, last)));
}
