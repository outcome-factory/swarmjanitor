// Made-up processes and folders judged by both engines: `node ops/fuzz-engines.mjs <seed> <process cases> <folder cases>`.
// The Node engine judges each random case (test/_lib/fuzz.mjs); `cargo test` then runs the Rust judge on the same cases
// (rust/tests/cases.rs and folder_cases.rs, which read `SJ_CASES_DIR`). A difference fails a Rust test, named by case id.
import { spawnSync } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { makeCases } from "../test/_lib/fuzz.mjs";

const [seed = "1", processCases = "40000", folderCases = "200"] = process.argv.slice(2);
const made = await makeCases({ seed: Number(seed), processCases: Number(processCases), folderCases: Number(folderCases) });
const dir = mkdtempSync(join(tmpdir(), "fuzz-cases-"));
writeFileSync(join(dir, "processes.json"), JSON.stringify(made.processes));
writeFileSync(join(dir, "folders.json"), JSON.stringify(made.folders));
console.log(`[${new Date().toISOString()}] ${made.processes.length} process cases, ${made.folders.length} folder cases, ${made.verdicts} verdicts in ${dir}`);
const run = spawnSync("cargo", ["test", "--locked", "--test", "cases", "--test", "folder_cases", "--", "--nocapture"], { cwd: new URL("../rust/", import.meta.url), env: { ...process.env, SJ_CASES_DIR: dir }, stdio: "inherit" });
process.exit(run.status ?? 1);
