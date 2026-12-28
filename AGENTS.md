# AGENTS.md

Swarm Janitor is a Node engine (`src/`, `bin/`) with a Swift probe (`mac/`). A Rust engine is in `rust/`; the `engine` setting picks which one cleans ([docs/rules.md](docs/rules.md), "Which engine cleans").

## Before you edit `rust/`

Read [docs/rust.md](docs/rust.md) first. It holds the crates allowed, the threads rule, how to read processes, memory and folders, the unsafe rule, the build profile, and the memory and CPU budget for each part. A change that breaks a budget there is a regression.

## Commands

Node: `node --test test/<file>.test.mjs` for one file; CI runs the whole suite (`npm test`). Swift: `swift test --package-path mac` runs the Spotlight helper rules and the probe tests, and builds `swarmjanitor-probe`, which the Node engine test starts. CI runs both on macOS, Swift first.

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

## Docs

The README is the page a new visitor reads: what the tool does, what it clears, what it never touches, how to install it. Install, removal and checks live in [.github/CONTRIBUTING.md](.github/CONTRIBUTING.md). Engine detail lives in `docs/`: [engine.md](docs/engine.md) (loops, logs, self-test), [rules.md](docs/rules.md) (owners, rules, the judge, the acts), [commands.md](docs/commands.md) (every command, setting and the removal steps) and [dashboard-api.md](docs/dashboard-api.md). Change the guide in the same pull request as the behaviour it describes. A README claim, number or command must have been run or read from code; `test/readme.test.mjs` checks the links, the order of the README and that the picture is rebuilt from its spec. A change to visible README text needs the owner's yes again.

## Rules

- Public repository: no personal name, email, path or machine detail in code, commits or notes.
- Every memory or CPU claim carries a measurement or a source link. The result goes on the ticket as proof, and the pull request text can quote it; it never goes in a file of this repository. docs/rust.md holds limits, rules and design choices only.
- A pull request that changes rust/ is not merged until its Mac measurement and its cargo test, clippy and fmt results are on the ticket; a follow-up ticket is not opened for a missing proof.
- A pull request that deletes a file, a test above all, names it and says where its work went or why it is no longer needed.
