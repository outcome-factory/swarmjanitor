// Runs the "window-period" check on this Mac and adds its four lines to ~/.swarmjanitor/results.jsonl (src/window-check.mjs).
import { platform } from "../src/platform/index.mjs";
import { checkWindowPeriods } from "../src/window-check.mjs";

const lines = checkWindowPeriods({ resultsDir: platform.settingsDir() });
for (const l of lines) process.stdout.write(`${l.case}: ${l.ok ? "ok" : "FAILED"}\n`);
process.exitCode = lines.every((l) => l.ok) ? 0 : 1;
