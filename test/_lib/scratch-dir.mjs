// One scratch folder under the system temp folder; `prefix` names it so a leftover is easy to trace.
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

export const scratchDir = (prefix) => mkdtempSync(join(tmpdir(), `${prefix}-`));
