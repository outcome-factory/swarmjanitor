---
kind: fix
title: Drive three more rules in the live-rules check
sentence: The daily live-rules check now drives closed ticket folders, finished board runs and idle tool servers on planted items.
no-note: internal check of the Rust engine
---

Adds drivers for closed-ticket-folders, finished-board-runs and idle-tool-servers to `rust/src/liverules.rs`. The two board rules plant a finished and a live folder, find them with the rule's finder, judge them with the board folder judge and clear the finished one through the act. The idle-tool-servers reading is ok false for now: the loop never sets `mem_long`, so a tool server under an open session is always kept.
