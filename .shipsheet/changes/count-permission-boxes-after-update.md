---
kind: fix
title: Count permission boxes after an update
sentence: The update check counts the macOS permission boxes shown after each update.
no-note: internal check number in the results file
---

The `update` line in `results.jsonl` gets `boxes`: the most permission boxes seen for Swarm Janitor in the window list over the 10 minutes after the restart. The count reads the system window list and never answers a box. A list that cannot be read gives no `boxes`, never 0.
