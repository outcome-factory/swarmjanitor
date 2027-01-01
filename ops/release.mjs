// What an installed copy runs or builds, by engine. The release itself is made by Shipsheet (.github/workflows/release.yml); it
// skips a merge that changes only the files in .shipsheet/not-shipped, and test/release.test.mjs keeps that file equal to the
// complement of the lists here. Tests, words, pictures and CI files restart no engine. This is the one list: `swarmjanitor update`
// (src/setup.mjs) restarts the Node engine only for a change that matches NODE_ENGINE, and builds and restarts the Rust engine
// only when its tree (rust/ and the two json files) changed.
import { isRustInput } from "../src/rust-inputs.mjs";

export const NODE_ENGINE = /^(?:src\/|bin\/|mac\/(?!Tests\/)|package\.json$|ops\/(?:error-tickets|finds-finished)\.mjs$)/;
// The Rust build inputs are the one list in src/rust-inputs.mjs (rust/ and the json files it compiles in with include_str!).
export const RUST_ENGINE = { test: isRustInput };
export const INSTALLED = { test: (p) => NODE_ENGINE.test(p) || isRustInput(p) };
