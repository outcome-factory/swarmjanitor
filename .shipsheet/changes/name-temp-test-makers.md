---
kind: fix
title: Name the maker of temp test folders
sentence: The cleaner names Swarm Janitor as the maker of its own test folders left in the temp folder.
no-note: internal fix to the maker list
---

Adds a `makers.json` entry for the `sj-` temp folders that this repository's tests make. Node and the Rust engine read the same file; a fixture case pins both, and a temp folder no fact ties to a maker stays unknown.
