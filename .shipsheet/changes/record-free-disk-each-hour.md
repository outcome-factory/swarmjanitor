---
kind: fix
title: Record free disk each hour
sentence: The Rust engine records the free share of the disk each hour, and marks an hour under 10 percent free as not ok.
no-note: internal check line in the results file
---

Adds the `disk-stays-free` line to `results.jsonl` (`rust/src/diskfree.rs`), through the one append function. The loop reads the free share of the data volume each turn and keeps the highest of the hour; the line's `ok` is false when the whole hour stayed under 10 percent free. It only reads the volume.
