---
kind: fix
title: Check each rule has a caller every day
sentence: The Rust engine plants a finished and a live item for each rule every day and records whether every rule has a caller in its loop.
no-note: internal check written to results.jsonl
---

Adds `rust/src/liverules.rs`: once a day the loop plants a finished and a live item for each rule in its own `live-rules/` folder of the settings folder and adds `{"at","check":"live-rules","ok"}` to `results.jsonl`. `ok` is false while a rule has no caller in the loop. Unit tests cover the kept, no-caller, lost-item and once-a-day cases.
