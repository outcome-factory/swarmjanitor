---
kind: fix
title: Record whether memory heat ends within 5 minutes
sentence: The Rust engine now writes an hourly reading that says whether every memory-hot spell ended within 5 minutes.
---

A new check `memory-heat-ends` joins `checks run all` (the hourly launchd job that `checks install` starts, so it runs by itself after an update). Each hour it reads the memory spells that ended since its last reading, planted (`"planted":true`) and real, and any spell kept open in `rust-spell.json`. It adds `{"at","check":"memory-heat-ends","ok","spells","planted","longestSec"}` to `results.jsonl` through `fullpass::append_line`; `ok` is false when a spell lasted over 300 seconds or an open one is older than that.
