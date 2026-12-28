// The "window-period" check plants a 40 day history in a folder of its own and adds one result line for each period.

import "./_lib/hermetic-env.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { readResults } from "../src/results.mjs";
import { checkWindowPeriods } from "../src/window-check.mjs";
import { totalsDir } from "../src/totals.mjs";

const NOW = Date.UTC(2026, 11, 24, 12, 0, 0);

test("window-check: each period reads the planted totals and adds one line to the results", () => {
	const resultsDir = mkdtempSync(join(tmpdir(), "window-results-"));
	const lines = checkWindowPeriods({ resultsDir, now: NOW });
	assert.deepEqual(lines.map((l) => [l.case, l.ok]), [["6h", true], ["day", true], ["week", true], ["month", true]]);
	const written = readResults(resultsDir).filter((r) => r.check === "window-period");
	assert.deepEqual(written.map((r) => [r.case, r.ok]), [["6h", true], ["day", true], ["week", true], ["month", true]]);
	assert.equal(written[0].at, new Date(NOW).toISOString());
});

test("window-check: a history that does not reach back fails the periods it should cover", () => {
	const resultsDir = mkdtempSync(join(tmpdir(), "window-results-"));
	const lines = checkWindowPeriods({ resultsDir, now: NOW, afterPlant: (dir) => rmSync(totalsDir(dir), { recursive: true, force: true }) });
	assert.deepEqual(lines.map((l) => [l.case, l.ok]), [["6h", true], ["day", false], ["week", false], ["month", false]]);
});
