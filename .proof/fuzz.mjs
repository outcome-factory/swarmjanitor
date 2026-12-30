import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { scoreCheck, CASES } from "../src/score-check.mjs";
const NOW = Date.UTC(2026, 11, 24, 12, 0, 0), H = 3.6e6;
const iso = (ms) => new Date(ms).toISOString();
let seed = 7; const rnd = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
const bad = {};
for (let i = 0; i < 300; i++) {
  const dir = mkdtempSync(join(tmpdir(), "f-"));
  const node = [{ at: iso(NOW - 40 * 24 * H), start: true }], rust = [];
  const n = 2 + Math.floor(rnd() * 12);
  for (let k = 0; k < n; k++) {
    const t = NOW - rnd() * 23 * H; const proc = rnd() < 0.5;
    const a = proc ? { act: rnd() < .8 ? "end" : "pause", subject: "process", rule: "r" + Math.floor(rnd()*2), target: `${Math.floor(rnd()*4)} (p${Math.floor(rnd()*3)})`, done: rnd() < .9, freedMb: rnd()<.2?null:Math.floor(rnd()*500), freedCpuPct: rnd()<.2?null:rnd()*10 }
      : { act: "remove", subject: "folder", rule: "t", target: "/f/" + Math.floor(rnd()*4), done: rnd() < .9, freedBytes: rnd()<.2?null:Math.floor(rnd()*1e9) };
    (rnd() < .5 ? node : rust).push({ at: iso(t), act: a });
    if (proc && rnd() < .3) node.push({ at: iso(t + rnd()*5*6e4), relief: "respawning", name: a.target.replace(/^\d+ \((.*)\)$/, "$1") });
  }
  for (let k = 0; k < 3; k++) node.push({ at: iso(NOW - rnd()*20*H), self: { rssMb: 40, peakMb: 50 + rnd()*10, cpuPct: rnd() } });
  const w = (f, l) => writeFileSync(join(dir, f), l.sort((a,b)=>a.at<b.at?-1:1).map((x) => JSON.stringify(x)).join("\n") + "\n");
  w("engine.log", node); w("rust.log", rust);
  const r = scoreCheck({ dir, now: NOW });
  for (const l of r.lines) if (!l.ok && r.app.right!==null && !String(l.reason).includes("empty") && !["missed","left-alone"].includes(l.case)) { bad[l.case] = (bad[l.case]||0)+1; if (bad[l.case]===1) console.log(l.case, JSON.stringify({app:r.app,script:r.script}), dir); }
}
console.log(bad);
