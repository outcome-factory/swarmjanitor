---
kind: fix
title: End agents of cancelled runs when the Mac is hot
sentence: When the Mac is held for heat, the agent of a cancelled run now ends at once instead of after 30 quiet minutes.
---

The `quiet-headless-job` rule now ends a headless job whose board run is over (done, failed or cancelled) as soon as CPU or memory is hot, without waiting for `quietMinutes`. A job of a live run, and every job on a cool machine, keeps the old wait. The Rust engine's rule of the same name does the same.
