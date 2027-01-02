---
kind: fix
title: Check a fresh install cleans within 10 minutes
sentence: A daily check now installs the newest release in a new home folder, plants a finished item and records whether it was cleared with no question.
---

`checks run fresh-install` (`rust/src/chk_fresh.rs`) clones the newest release tag into a made-up home folder, runs `setup` there with no input, starts the engine, plants an orphan headless browser and appends `{"at","check":"fresh-install","ok","reason"}` to `results.jsonl`. A failed install, an install that asks or runs past 10 minutes, and an item left standing after 10 minutes each write `ok` false. The hourly `checks` agent runs it as the last check, at most once a day.

The check finds node in the PATH folders, `/usr/local/bin` and `/opt/homebrew/bin`, and runs `setup` and `run` with a PATH of its folder plus `/usr/bin:/bin`, because launchd gives no node. When node is nowhere the reason says node is not installed; a setup that does not start and a setup that exits non-zero keep distinct reasons.
