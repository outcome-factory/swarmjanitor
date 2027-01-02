---
kind: fix
title: Drive the quiet-headless-job rule in the live-rules check
sentence: The daily live-rules check now drives the quiet headless job rule on planted items and writes its reading.
no-note: internal check of the Rust engine
---

Adds a driver for quiet-headless-job to `rust/src/liverules.rs`. It plants two session files of headless jobs, one under a finished board run and one under a live run, asks the loop's process question and reads whether the finished job was handed to the act and the live one kept.
