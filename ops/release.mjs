// The daily release: names the next version when the code an installed copy runs changed since the last one, else nothing.
// .github/workflows/release.yml calls it on a commit of main that passed every check, and `swarmjanitor update` installs
// only releases, so an installed engine restarts at most once for all the merges of a day.
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

// What an installed copy runs or builds. Tests, words, pictures and CI files restart no engine.
const INSTALLED = /^(?:src\/|bin\/|mac\/(?!Tests\/)|rust\/(?!tests\/)|package\.json$|ops\/error-tickets\.mjs$)/;

/** The version after `last` (`v0.1.4` gives `v0.1.5`); the first one when there is none. */
export function nextVersion(last) {
	const m = last?.match(/^v(\d+)\.(\d+)\.(\d+)$/);
	return m ? `v${m[1]}.${m[2]}.${Number(m[3]) + 1}` : "v0.1.0";
}

/** The version to release now, or null: `last` is the newest release (null when there is none), `paths` what changed since it. */
export const releaseFor = ({ last, paths }) => (!last || paths.some((p) => INSTALLED.test(p)) ? nextVersion(last) : null);

if (process.argv[1] === fileURLToPath(import.meta.url)) {
	const git = (...args) => execFileSync("git", args, { encoding: "utf8" });
	const last = git("tag", "-l", "v*.*.*", "--sort=-v:refname").split("\n")[0] || null;
	// An older commit than the last release (a late or repeated run) releases nothing.
	const ahead = !last || Number(git("rev-list", "--count", `${last}..HEAD`)) > 0;
	const paths = last ? git("diff", "--name-only", "--no-renames", "-z", last, "HEAD").split("\0").filter(Boolean) : [];
	console.log((ahead && releaseFor({ last, paths })) || "");
}
