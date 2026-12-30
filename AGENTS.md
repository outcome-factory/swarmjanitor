# AGENTS.md

Swarm Janitor is a Node engine (`src/`, `bin/`) with a Swift probe (`mac/`). A Rust engine is in `rust/`; the `engine` setting picks which one cleans (README, "The acts").

## Before you edit `rust/`

Read only the sections of [docs/rust.md](docs/rust.md) that fit your edit (find them with its headings): always "The bars" and "Choices" (crates, threads, unsafe, build profile); for a part's memory or CPU, its row in "Memory and CPU budget" and "How to measure"; for processes, folders or the walk, the matching "Design" and "Walk and look rules" sections; for a file the engine writes, "Files the Rust engine may write". A change that breaks a budget there is a regression.

## Commands

Node (unchanged): `node --test test/<file>.test.mjs` for one file; CI runs the whole suite.

Rust (run from `rust/`; run only the tests of the code you changed, by name):

| Step | Command |
|---|---|
| Build | `cargo build --release --locked` |
| Test | `cargo test --locked <test name>` |
| Lint | `cargo clippy --locked --all-targets -- -D warnings` |
| Format | `cargo fmt --check` |
| Size | `ls -l target/release/<name>` (disk size is not memory) |
| Memory | `/usr/bin/time -l target/release/<name> <args>` on a Mac, then read the "peak memory footprint" line; see docs/rust.md, "How to measure" |

A change under `rust/` runs the Lint and Format commands before its commit, not only the named tests: CI fails a push at either one.

CI takes a GitHub Mac only for a change that needs one: words and pictures take none, a change in `rust/` alone takes the Rust checks, a change in `src/`, `test/`, `ops/` or `bin/` alone takes the probe build and the Mac-bound Node tests (a test file that runs on Linux takes no Mac), anything else takes every check (`ops/ci-scope.mjs`). The Node tests that act the same on Linux run in the Linux job; only the files listed in `ops/node-tests.mjs` run on a Mac.

The engine runs on macOS only. Linux can build and unit-test the pure parts; a number measured on Linux is labelled Linux and never stands for a Mac number.

## Rules

- Public repository: no personal name, email, path or machine detail in code, commits or notes.
- Every memory or CPU claim carries a measurement or a source link. The result goes on the ticket as proof, and the pull request text can quote it; it never goes in a file of this repository. docs/rust.md holds limits, rules and design choices only.
- A pull request that changes rust/ is not merged until its Mac measurement and its cargo test, clippy and fmt results are on the ticket; a follow-up ticket is not opened for a missing proof.
- A pull request that deletes a file, a test above all, names it and says where its work went or why it is no longer needed.
