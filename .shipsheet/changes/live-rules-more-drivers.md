---
kind: fix
title: Drive seven more rules in the live-rules check
sentence: The daily live-rules check now drives seven more rules on planted items and writes one reading for each.
no-note: internal check of the Rust engine
---

Adds drivers for module-caches, playwright-browsers, dead-test-runs, runaway-agent-command and the three bulk-work rules to `rust/src/liverules.rs`. Each plants a finished and a live item, asks the rule the way the loop does and reads whether the finished one was cleared and the live one kept. The process drivers now read the settings folder of the check, so a planted `rules.json` can hold a rule's marks.
