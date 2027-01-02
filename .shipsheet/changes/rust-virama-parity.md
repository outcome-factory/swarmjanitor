---
kind: feature
title: Quit listed apps and cap runs
no-note: developer settings of the Rust engine, off until listed
---

Ports the two Virama steps that were in no engine: `quitApps` (listed open apps are asked to quit in the second process pass of a hot spell, never Terminal) and `kindCaps` (the newest runs over a kind's cap are paused, the oldest paused one comes back when a place is free and the Mac is cool). A drill plants all eleven Virama actions, runs the loop over them and writes a `virama-parity` reading to `results.jsonl` each hour through the `checks` program; an action the loop does not reach fails it.
