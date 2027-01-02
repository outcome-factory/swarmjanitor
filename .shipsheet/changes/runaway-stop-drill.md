---
kind: fix
title: Drill the runaway command stop every hour
sentence: The hourly checks now plant a harmless runaway beside a program to keep and record whether only the runaway stopped within 30 seconds.
---

The Rust checks program gains the `runaway` check (`rust/src/chk_runaway.rs`). It starts two `sleep` programs, ends one through the engine's own end act and adds `{"at","check":"runaway","engine":"rust","ok","sec"}` to `results.jsonl`; `ok` is false when the runaway outlives 30 seconds or the program to keep is stopped. It runs with the other hourly checks and only while the setting says rust.
