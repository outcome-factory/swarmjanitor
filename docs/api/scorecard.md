# The scorecard numbers

`GET /v1/scorecard` gives 11 numbers for each window (6 hours, day, week, month, each ending now). Each number has one rule. A number that was not measured is `null`, never 0: the engine log does not reach the window, or the thing it needs was never recorded. The log is the Node engine log plus the act, spell and `self` lines of the Rust engine log (`rust.log`), where the Rust engine writes the acts it does and, once a minute, its own memory and processor.

| Number (API field) | Rule |
|---|---|
| Right (`right`) | Folders removed and programs ended in the window that stayed gone. A program ended more than once is one program, judged by its last end in the window. |
| Wrong (`wrong`) | The same acts when the thing came back: a folder removed again at the same path within a day, a program of the same rule and name ended again within a day, or a program seen running again within 10 minutes of its end. |
| Missed (`missed`) | Things the judge lets go now that are still there, from the last walk (`status.json`). `null` when no walk fell inside the window. |
| Left alone, in gigabytes (`unclassifiedGb`) and its rule (`unclassifiedRule`) | The size of everything the last walk left alone (kept, never, backstop), in GB to two places. `unclassifiedRule` is `measured` when every left-alone folder has a size, and `estimated` when only some have: then the number is the mean size of the sized folders times the folders found, never shown as exact. Both are `null` when the walk fell outside the window or no left-alone folder has a size yet. The score check and the outside check use the same rule (`src/left-alone.mjs`). |
| Disk freed (`diskFreedBytes`) | Bytes of the folders removed that stayed gone. |
| Memory used (`ownMemoryMb`) | The engine's highest memory (`peakMb`, else `rssMb`) in its once-a-minute `self` lines. When the Rust engine wrote any `self` line in the window, only its lines count. |
| Processor used (`ownCpuPct`) | The mean of the engine's `cpuPct` in those `self` lines, in percent of one core. |
| Memory cleared (`memoryFreedMb`) | Megabytes of memory of the programs ended that stayed gone, each program once. |
| Programs stopped (`processesStopped`) | Programs the log says it ended, each target once. |
| Processor recovered (`cpuFreed`) | The CPU the ended programs that stayed gone were using, summed, in percent of one core. `0` when no ended program carried its CPU (`freedCpuPct`). |
| Hot times (`hotTimes`) | Memory-hot and CPU-hot spells that touch the window, each spell once. The Node log and the Rust log both hold spells; a spell in both with the start and the end within 2 seconds counts once. |

`src/score-check.mjs` (run by the engine each hour for 24 hours, and by hand with `ops/score-check.mjs`) reads the log without the engine's code, works out the same 11 numbers for the same hours, compares them with the app, and adds one line for each to `results.jsonl`: `{"at","check":"score","case","ok","reason"}` (`reason`: `same`, `app empty`, `script empty`, `both empty`, or `differ app=<a> script=<s>`). `case` is `right`, `wrong`, `missed`, `left-alone`, `disk-freed`, `memory-used`, `processor-used`, `memory-cleared`, `programs-stopped`, `processor-recovered` or `hot-times`. An empty number is `ok: false`. Run it with `node ops/score-check.mjs [--hours 6|24|168|720]`; it exits 1 when a line is false.
