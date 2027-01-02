---
kind: fix
title: Read each rule of the daily check by itself
sentence: The Rust engine now drives each rule on items it plants and writes one reading for each rule every day.
no-note: internal check written to results.jsonl
---

`rust/src/liverules.rs` writes one `live-rules` line for each of the 32 rules of `src/facts.json` each day: `{"at","check":"live-rules","rule","ok","reason"}`. A driver plants a finished and a live item of the rule's kind, asks the loop's own rule path (finder, judge, act) about those two items only, and `ok` is true only when the finished one went and the live one stayed. Rules with a driver now: dev-caches, test-folders, uv-cache-entries, module-caches, playwright-browsers, dead-test-runs, orphan-test-run, unconnected-tool-server, gone-session-leftover, orphan-headless-browser. A rule with no caller in the loop or no driver writes `ok` false with that reason. The planted items are cleared through the act of the engine, and a restart inside the day adds no lines.
