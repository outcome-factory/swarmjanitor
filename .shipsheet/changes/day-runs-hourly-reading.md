---
kind: fix
title: Record each hour whether the Rust engine finished a pass
sentence: The hourly checks program now records, each hour, whether the Rust engine finished a cleaning pass.
---

`checks run day-runs` (also part of `run all`, so the installed hourly agent runs it with no new setup) adds one `{"at","check":"day-runs","ok"}` line to `results.jsonl` through the one writer. `ok` is true when a `full-pass` line of the Rust engine with no fault lies in the hour before the run, and false otherwise. A run less than 55 minutes after the last `day-runs` line adds nothing, so a restart never doubles an hour.
