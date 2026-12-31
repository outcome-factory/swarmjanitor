/**
 * The one list of what the Rust build embeds or compiles: `swarmjanitor update` (src/setup.mjs) builds again when the git id of
 * one of these changed, and the release rule (ops/release.mjs) releases when a changed path is one of them. A name ending in "/"
 * is a folder; `RUST_INPUT_SKIPPED` are the folders inside one that the build never reads.
 */
export const RUST_INPUTS = Object.freeze(["rust/", "src/facts.json", "src/makers.json", "docs/api/openapi.json"]);
export const RUST_INPUT_SKIPPED = Object.freeze(["rust/tests/"]);

/** The names `git rev-parse HEAD:<name>` takes for the inputs (a folder without its slash). */
export const rustInputRevs = () => RUST_INPUTS.map((p) => p.replace(/\/$/, ""));

/** True when the repository path `p` is a Rust build input. */
export const isRustInput = (p) => !RUST_INPUT_SKIPPED.some((s) => p.startsWith(s)) && RUST_INPUTS.some((i) => (i.endsWith("/") ? p.startsWith(i) : p === i));
