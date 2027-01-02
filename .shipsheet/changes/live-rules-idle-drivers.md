---
kind: fix
title: Drive idle dev servers and simulators in the live-rules check
sentence: The daily live-rules check now drives the idle dev server and idle simulator rules on planted processes.
---

`rust/src/liverules.rs` gains drivers for `idle-dev-server` and `idle-simulator`. Each primes the loop's quiet clock with a look two hours earlier, then asks the loop's own process question about a finished and a live planted process. Sixteen of the 32 rules now have a driver.
