---
kind: fix
title: Drive the scratch and temp folder rules in the live-rules check
sentence: The daily live-rules check now drives the session scratch, temp entries and private temp folders rules on planted items and writes their readings.
no-note: internal check of the Rust engine
---

Adds drivers for session-scratch, temp-entries and private-tmp-folders to `rust/src/liverules.rs`. Each plants a folder of a session that is over and a folder of a live session under the test root, finds them with the rule's own finder, asks the rule's judge and removes only the one the judge lets go through the act.
