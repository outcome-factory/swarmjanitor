# Rust guide

Read the sections that fit your edit (AGENTS.md lists them). It says what the Rust engine may use, what each part may cost, how to measure it, and why the design is as it is.

**No measurement results here.** A result goes on the ticket, as proof that its line is met, and the pull request text can quote it. The raw output stays in the log of the build. This page holds limits, rules and design choices only, and changes only when one of those changes. Results recorded before this rule: [this page on 2026-12-26](https://github.com/outcome-factory/swarmjanitor/blob/64ec73e/docs/rust.md).

## The bars

- CPU: at most one hundredth of the Node engine's.
- Memory: at most 5 MB physical footprint at its highest.
- Fixed: one watcher that always runs, with the one-second watch. No start-on-demand design.
- Floor: a program that only sleeps holds 1.18 MB in C, 1.22 MB in Rust with no standard library and 1.23 MB in Rust with it, on the dev Mac (owner's measurement, 2026-12-24). The Node engine holds 76 MB, 115 MB at its highest. So 5 MB leaves about 3.8 MB for everything the engine does.

## Lessons of the first try

Trash Panda pull request 92 was slower and heavier than Node because it was written before anyone checked what costs time and memory. Rules taken from that:

1. Measure each part as a small program first, on the target Mac, before it joins the engine.
2. A size on disk is not memory in use. Compare like with like (see Forma and Sculta below).
3. Every part has a budget in this file. A part with no budget is not merged.

## Choices

| Topic | Choice | Reason and source |
|---|---|---|
| Crates | None today: `rust/Cargo.toml` has no dependency. `libc` (MIT or Apache-2.0) is the only crate allowed; add it or another only with a measured gain, given in the pull request. | `libc` declares every call this engine needs for macOS: `proc_listpids`, `proc_pidinfo`, `proc_pid_rusage`, `proc_pidpath`, `proc_name`, `getattrlistbulk`, `host_statistics64`, `task_info`, `sysctlbyname`, `kevent`, and the struct `rusage_info_v4` with `ri_phys_footprint` ([libc source, apple/mod.rs](https://github.com/rust-lang/libc/blob/main/src/unix/bsd/apple/mod.rs)). `mach_task_self` was not found in that file; declare it by hand (see Unsafe). No async runtime, no `serde` (hand-write the one-line JSON logs), no `regex`, no `sysinfo`. Allocator stays the system one, in its space-saving mode: macOS reads `MallocSpaceEfficient` once, at start, so the loop starts itself again once with it set (`rust/src/sys/spacemalloc.rs`; `exec` keeps the process id, and a value the caller already set is kept). The default mode keeps free blocks of small allocations dirty, and the footprint then holds about twice the live heap. A separate allocator is not added: alternative allocators "are likely to increase binary size" ([Perf Book, build configuration](https://nnethercote.github.io/perf-book/build-configuration.html)). |
| Threads | One thread for the loop. The one other thread allowed is the reader that ends a runaway owner command (`rust/src/owners/command.rs`), which stops with the command. | Each extra thread costs a stack and runtime state; the walk of 40,000 folders is 97 percent system time on one thread (measured), so threads would not cut it. A thread pool buys nothing the bar needs. Reopen only with a measured case; a new thread needs a budget row. |
| Processes | `proc_listpids` and `sysctl KERN_PROC_PID` for each id, for pids and owners (`KERN_PROC_ALL` stays the fallback) (all owners; libproc `proc_pidinfo` saw only the caller's), `proc_pid_rusage` for the footprint of chosen candidates. The existing Swift probe reads `sysctl` `KERN_PROC` and libproc the same way ([Probe.swift](../mac/Sources/SwarmJanitorCore/Probe.swift)). Never start `ps` or `top`. | Node's `top -l 1` takes about a quarter second per reading and starts a program ([memreader.mjs](../src/memreader.mjs)). `ri_phys_footprint` is the physical footprint, the number the bar is stated in ([libc struct](https://github.com/rust-lang/libc/blob/main/src/unix/bsd/apple/mod.rs)). |
| Memory pressure | Level: `sysctlbyname("kern.memorystatus_vm_pressure_level")`, as the probe does now. Wait without polling: a `kqueue` with `EVFILT_VM` / `NOTE_VM_PRESSURE` ([xnu sys/event.h](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/event.h)), or the dispatch memory-pressure source ([Apple docs](https://developer.apple.com/documentation/dispatch/dispatch_source_type_memorypressure)). | The one-second watch can be one `kevent` call with a one-second timeout: it sleeps in the kernel. Mac: a `kevent` wait with `EVFILT_VM` held 1.20 MB; no event arrived during the test, so delivery is not yet observed (see "Memory pressure"). |
| Folders | One thread, depth first, a stack of folders. `getattrlistbulk` reads names and types for many entries per call ([man page](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/getattrlistbulk.2.html)); fall back to `readdir`. Cache one 16-byte entry per folder (a 64-bit hash of its path and its mtime); never keep the paths. | Mac, measured: 40,201 folders, `getattrlistbulk` with an 8 KB buffer and a fixed table of 65,536 eight-byte entries: 1.8 MB peak, about 1.2 s CPU. `std::fs::read_dir` with a `HashMap` held 3.8 MB. Linux proxy: 1.9 MB, 0.23 s. |
| Changes | FSEvents ([docs](https://developer.apple.com/documentation/coreservices/file_system_events)), in `rust/src/sys/fsevents.rs`: a stream on a private dispatch queue (no run loop thread of our own), folder level, one second of coalescing. It feeds `Walker::pass_events`; the folder-times pass stays as the fallback. | Measured on a Mac: the event-fed repeat pass costs about 0.2 percent of Node's repeat walk. |
| Errors | `Result<T, E>` with one small enum error; no `unwrap` or `expect` outside tests; `panic = "abort"` so a panic ends the process and launchd restarts it. One JSON log line per error, same fields as [docs/telemetry.md](telemetry.md). | [Rust API guidelines](https://rust-lang.github.io/api-guidelines/): functions return `Result` with meaningful error types. [Cargo profiles](https://doc.rust-lang.org/cargo/reference/profiles.html): `panic = "abort"` terminates the process on panic. |
| Unsafe | Allowed only in `rust/src/sys/`, one small function per system call, each with a `// SAFETY:` comment, returning a safe type. Nothing else in the library crate uses `unsafe` (`#![deny(unsafe_code)]` outside `sys`). The trial programs in `rust/src/bin/` (`argsread`, `pass400`, `pressure`, `lookprobe`) may call a system function directly; they are not part of the engine. Each wrapper has a test that runs the real call on the test machine (macOS) and checks the shape, and a test that feeds the parser a captured buffer. | [Rustonomicon, FFI](https://doc.rust-lang.org/nomicon/ffi.html); [The Rust Book, unsafe](https://doc.rust-lang.org/book/ch20-01-unsafe-rust.html). |
| Build profile | `opt-level = "s"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true`. | Defaults are `opt-level 3`, `lto false`, `codegen-units 16`, `panic unwind`, `strip none` ([Cargo profiles](https://doc.rust-lang.org/cargo/reference/profiles.html)). The Perf Book names these settings for size and says to benchmark ([build configuration](https://nnethercote.github.io/perf-book/build-configuration.html)). Measured (Linux musl, sleep and walk programs): 370 KB and 388 KB on disk. Binary size does not set memory in use; resident code pages do, so measure both. |
| Signing and start | On Apple silicon the program must carry a signature to run; `codesign -s - <binary>` gives an ad-hoc one (see [Apple, code signing](https://developer.apple.com/documentation/security/code_signing_services)). launchd starts it with `KeepAlive` and a low-priority `ProcessType` ([launchd.plist man page](https://developer.apple.com/library/archive/documentation/Darwin/Reference/ManPages/man5/launchd.plist.5.html)); the Node engine's job file already does the restart. | Not measured. |

## The engine setting

The `engine` setting (`node` or `rust`) picks the engine that cleans. The acts (`rust/src/act.rs`) and the setting with its lease (`rust/src/engineswitch.rs`) are the only code of the crate that signals a process or removes a folder, and `tests/no_harm.rs` limits what those two files may name. Each act takes the lease and reads the setting again at that moment, as `src/engine-switch.mjs` does, and a test of the Node suite checks the two follow one protocol. `clean.rs` is the one caller of the folder removal and of the process end and hold: a folder is reached only through a judge that holds a `Cleaner`, and a process through the `LookJob` of the process turn, which the engine builds with one `Cleaner` and the owner readers (`OwnerSet`, loaded for the look and dropped after it). Both acts run only while `settings.json` names rust. The release binary links only system libraries.

### Attacks on the acts

`rust/tests/attack_acts.rs` and `test/attack-acts.test.mjs` try, with planted things in a test folder only, to make each engine end or remove what it must keep: an id used again, a folder that is in use, gains a file or becomes a link, a name that is not text, a mount point, a failing or cut-off list, a full disk, a crash in a removal, a clock change, both engines at once and broken settings. Each case ends in a keep. An act refuses a mount point and a name that is not text; the Node wait before a force-end counts polls, not the clock. `rust/tests/unsafe_reasons.rs` fails any `unsafe` with no `SAFETY:` comment. `node ops/fuzz-engines.mjs <seed> <process cases> <folder cases>` has the Node engine judge random made-up processes and folders and the Rust tests read them (`SJ_CASES_DIR`); a difference names its case.

## Memory and CPU budget

Limits, as peak physical footprint in MB. The basis of a row marked estimate is arithmetic, not a measurement.

| Part | Limit | Basis |
|---|---|---|
| Floor (a program that only sleeps) | 1.2 | Measured |
| Process list and owners | 0.9 | Measured |
| Judge (rules, 400 verdicts, no regex) | 0.15 | Estimate |
| Walk, 40,000 folders | 0.6 | Measured |
| Log | 0.02 | Estimate |
| Wait (`kevent`) | 0.0 | Measured |
| **Total, if nothing is freed between parts** | **2.9** | 2.1 MB left under the 5 MB bar |
| Owner reader: process | 0.1 | Measured |
| Owner reader: headless session files | 0.1 | Measured |
| Owner reader: command (`ownerCommands`) | 0.5 | Measured |
| Owner reader: board records file | 2.8 | Share given to it |
| Owner readers: desktop records, transcripts | none yet | The whole-engine bar applies |
| Git folder reader (`gitobj.rs`, plain-copy finder) | 1.0 | Measured |
| Status rows of a walk (`status.rs`) | 0.1 | Estimate: at most 200 rows and 200 listed paths of a state, never a list of every folder |
| API reads (`api.rs`, `apilog.rs`) | 2.0 | Limit, held by the test `every_read_together_adds_under_the_read_budget_and_a_repeat_costs_little`. In a walk's rest the loop reads only while the footprint plus this share stays under the 5 MB bar (`serve_if_room`) |

**The gap.** The owner readers do not all fit in the 2.1 MB that is left, so they run one after another and each drops its tables after its pass. The desktop and transcript readers have no share of their own yet; their tickets bring them under the whole-engine bar.

CPU limits:

| Work | Limit |
|---|---|
| Steady work of the engine | one hundredth of Node's, about 0.03 ms each second |
| Re-read of every process, each 60 s | 1.8 ms |
| Repeat transcript look over 500 sessions | 0.15 ms |

What enforces them: the `mac` job of `ci` fails a pull request when the loop's peak is over 5 MB, `rust/src/report.rs` marks a report over the bar, and the constants are in `rust/src/consts.rs`.

Accepted, on purpose: the first look costs about 40 ms once per start, because every process is new at that moment. No folder is judged or removed before one full look at what uses it, and that safety is worth more than 40 ms once. The CPU bar is for steady work, so it applies to the re-read, not to this one read.

## How to measure

- Memory: `/usr/bin/time -l <program>` on a Mac, the "peak memory footprint" line; or `proc_pid_rusage` with `RUSAGE_INFO_V4`, field `ri_phys_footprint`, read for the program's own pid; or `footprint <pid>`. Do not use RSS: it counts shared system library pages, and it misses memory that macOS compressed.
- CPU: `ri_user_time` plus `ri_system_time` from the same call, or `getrusage` over the loop.
- The installed engine on the real folders: `cargo run --release --bin measure` (`rust/src/bin/measure.rs`; `--bin <program>` names another build). It copies the saved files of the settings folder to a temporary folder, sets the engine setting of the copy to `rust` (so the own cache and the status files run as live) and starts the program the launchd file names (or `--bin`) with the installed arguments on that copy, the real `cache.json` included, with `--no-acts yes` added: no act runs whatever the setting names, but every check before a removal runs as live and only the delete is left out (a walk that removes folders holds the memory of those checks, so a measure without them reads low). It prints the time, the processor time and the peak memory of the first walk, of `--later` (default 5) later walks `--every` seconds apart (default 3; the live engine walks every 900), and of the first walk of a second start (a restart), then the last walks of the live engine. The live engine's folder is only read. The peak memory is the highest of the run so far, not of one walk. The walk's time is `ms` of the `walk` log line.
- Compare with Node on the same Mac, the same tree and the same number of passes.
- Say in the result: the machine kind, the build, the number of runs, and whether the tree was made up.
- Linux is a proxy: [rust-experiments/run.sh](rust-experiments/run.sh) polls `VmHWM` and CPU ticks. A Linux number is labelled Linux and never stands for a Mac number.
- Linux with no C compiler: set `CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld` and run from `rust/` with `--target x86_64-unknown-linux-musl`, which links with the linker that ships with Rust.
- The peak footprint of `/bin/ps` itself: `/usr/bin/time -l /bin/ps ...` prints no "peak memory footprint" line for a setuid root program run by another user, only the maximum resident size. Run it as root for the true number. Without root, copy `/bin/ps` to a temporary folder (the copy is not setuid), time that copy with the arguments the engine uses (`-Eaxww -o pid=,lstart=,command=`, and `-o pid=,stat= -p <pids>`), read only the two summary lines (never print the `-E` output: it holds process environments), and label the result as a copy run as the owner.

## Small Rust tools and licences

| Tool | What it teaches | Licence |
|---|---|---|
| `ripgrep` and the `ignore` crate, `fd` | Parallel folder walk; we do not copy it (threads cost memory). | MIT or Unlicense / MIT or Apache-2.0 |
| `libc` crate | The calls above. | MIT or Apache-2.0 |
| Forma / Sculta ([README](https://github.com/wrong-nebula/forma)) | Single static binary, musl and LTO. | GPL-3.0-or-later per its README (one site lists MIT): **do not reuse its code.** |

Not checked: the licences of `ripgrep`, `fd` and the `ignore` crate were stated from memory of their repositories, not read in this run. Read the `LICENSE` files before any reuse.

**Forma and Sculta, compared like with like.** The README table gives "Binary / Install Footprint" 953 MB for Blender against about 5.7 to 7.2 MB native (2.96 MB WASM) for Sculta, and "Peak Memory RSS" 223 MB against about 6 to 14 MB (6.1 MB on macOS, 13.5 MB on Linux). Size on disk and memory are two numbers: the disk row mixes an install folder with one binary, and the memory row is RSS, not footprint. Even the small one needs 6.1 MB of RSS on macOS, above our 5 MB bar, so a small file is no proof of low memory. What they left out is the desktop stack, scripting and import of `.blend` files, which need an optional Blender bridge; their README names only "self-contained LTO musl binaries" and `wasm-opt -Oz`, no opt-level, codegen-units, panic or strip settings, and the method sits in two reports the run could not read.

## Design

### Cadence

The one-second watch, the walk every 15 minutes and the process list every 60 seconds are kept. A slower walk or process list is not a way to meet the bar.

### Walk pass that reads folder times only

Used only when the event stream does not start. It stats every known folder and opens one only when its time changed. It costs one `lstat` for each folder, so it cannot meet the CPU bar alone.

A folder's time changes only when an entry of that folder is added, removed or renamed. A file written deeper down is not seen by this pass. A rule that needs file contents or sizes needs a read, or the event stream.

### Desktop session records: the file event stream

The loop watches the desktop app's session record folders at file level, with the transcript history. A look in step with the stream reads a record again only when the stream names it, and keeps the tables built from the records (by id, by path, the folders above) until one changes. A quiet look then does no `readdir`, no `stat` and no rebuild. One full look runs first, and again after lost events, a new app folder, or a record folder the stream does not watch. The cache holds each record as the hash of its file's path, the hash of its change text, and one allocation of hashes: no path and no text. A record that vanished is told by the folders the walk read, not by a path.

### Walk design that meets the bar: the file event stream

- FSEvents names the folders that changed (folder level, one second of coalescing), so the cost follows the changes, not the number of folders. An event turn gives the names to the list of repositories, the verdict index and the transcript reader; it walks no folder.
- With the stream on, the loop counts no folders and keeps no tree of them, and the `walk` and `events` lines have no `folders`, `opened` or `changed` field: nothing read them, and a count of millions of folders costs hours. Candidates are found apart from any walk.
- Without the stream, each timed walk is the folder-times pass, and its `walk` line has the three counts.
- The stream names real paths, so each walk root is resolved before the stream starts.
- The file level flag is on for the transcript history only, so a build that writes a source tree names no file.

### A restart replays the event history

After each timed walk the loop keeps the event id read before that walk, and for each root its path, device, inode and the UUID of its volume's event history (`rust/src/replay.rs`, `walk-replay.bin`). It is written only after the walk has ended, so a crash replays and never skips. The first walk after a start asks FSEvents for the folders changed since that id: the list of repositories looks at them again, and every kept verdict of a folder at or above one of them is due. Everything under the roots counts as lost, so every kept verdict under them is due and the repositories are looked for again, when there is no stored id, the file is corrupt or of another format, the roots changed, or a volume has no or another history. A fault found while the history is read costs only its own root: each root has its own stream and verdict, and a root with `MustScanSubDirs`, dropped events, a moved root, a mount or unmount, too many folders changed, or a stream that did not start counts as lost alone. The wait for all roots is 60 s; the root it runs out in and every root after it count as lost, and the roots read before stay judged from their history. The `replay` log line says `replay` with `lostRoots` above 0 for such a start, and `lost` only when nothing could be read. The temporary folders outside the roots are in no stream; their verdicts wait for their due times.

### A folder is judged again only when its keep is due

`rust/src/index.rs` holds one line for each folder the judge kept, in `walk-index.list`. Only a keep that a change to the files cannot lift is held: a recent change (a later write, removal or rename gets the present time, so it only keeps longer; due when the change found has grown old), the folder's own name, and a checkout git could not be asked about (whatever lifts it can only let the folder go; due when an event names something under it, when events under it were lost, when it or its git folder's `HEAD`, `index` or `refs` changed, which covers the temporary folders, and by its age). Every keep about a process, an open file, a session, a lock, git's answer or a failed read, and any reason the list does not name, is asked on every walk. A removal is never held: it is judged by a full fresh look. All lines are due when the rules, the settings, the engine, the restart or the low space mark change; one line is due when its folder is another one or its owner answers differently, and within 24 hours. Once a week a walk asks everything and the `index` log line says how many held keeps it answered otherwise. The lines stay in the file, not in memory (`rust/src/linetable.rs`: a hash table of fixed slots that a lookup reads a few of), so their number does not move the engine's peak memory; a walk writes a copy of the file and renames it over the old one.

### The skipped walk is compared with a full walk at random

`rust/tests/index_random.rs` makes a tree of repositories and plain folders change at random (a new repository, a copied repository, an untracked, edited, staged, committed, stashed or removed file, a commit on a new branch, a removed folder), moves the clock on by hours and weeks, and walks each time twice: with the index and fresh. The index walk is started after a restart, after a lost event history, after a restart with no readable history, or fed the changed folders. A removal the index walk makes that the fresh walk does not make fails the test, and so does a removal only the fresh walk makes. The seeds are fixed; `SJ_RANDOM_SEEDS=<n>` runs more. It runs on a Mac and takes under 2 minutes.

### Events name what to find again

`rust/src/finds.rs` keeps the repositories and plain copies in `walk-found.list`. Before a walk it looks again at each folder an event named, as far down as the finder reads, and at what changed or was renamed under it; a new repository is added to the list alone, and its worktrees are read from it at each walk. A folder already there that the new repository makes a copy of waits for the hourly look. A process that reads the list at its start sweeps the folders right under each root once. The whole look runs after an hour or under other roots, the fallback for a dropped event. A listed repository that lost its `.git` folder and a copy that gained one are left out as the file is read, and every answer and removal is judged from the disk.

### The disk is read again before every delete

A list of the walk can be old, empty or missing, and the list decides which rule judges a folder. So just before each delete `rust/src/ownnow.rs` reads the whole tree of that path, taking nothing from a saved list. A path that is, holds or lies in a copy of a repository (the finder's own test, on every folder inside), a repository, a linked worktree, a bare repository, a board's folder, a scratch group or a temp folder stays, and so does one with a part that cannot be read. The temp and scratch rules alone may remove a folder with a checkout inside, because their fresh look asks git about each one. `Acts` then compares the folder's inode and times before it deletes. The look holds its memory to a few hundred kilobytes over the walk: a folder's names are read as sorted 64-bit hashes (the user temp folder has tens of thousands, and a set of the names as text, with a list of the paths of its folders, held about 7 MB for each look), a folder's subfolders wait as their names in one text and never as paths, the known repositories are held as hashes of their paths and their remote top-level names as one block of hashes (read as the repositories are found, so no list of them is held), and each act line goes to the log as the act is done. `rust/tests/own_now_peak.rs` asks 1,000 refused removals in a temp folder of 41,000 entries, with 21,000 known repositories, and fails when the look adds over its share (1.6 MB) to the footprint held before it.

### Memory pressure

The level is read with `sysctlbyname`. No simulation is run, because it needs root. The side-by-side run records the first real event: the loop logs one `pressure` line (time and level) each time the level changes.

The walk runs at every level and never stops for memory: pressure often comes from a disk too full to swap, so stopping the cleaner makes both worse. It reads the level once after each 50 ms slice of work, never before each folder. At normal (or unreadable) it does not rest. At warn it sleeps 100 ms after each slice, at critical 250 ms. The report refresh and the choice pass run at each rest.

### Owner readers cadence

At 500 sessions on a 2 minute pass, four readers miss the CPU bar. Decision (2026-12-25): a slower pass for each, longer by the size of its miss. Decision (2026-12-26): the four read together on a Mac still missed the bar by their sum, so the desktop and board passes were widened again; the bar holds for the sum of the four. The values are in `consts.rs`, and `rust/tests/parts.rs` pins them.

| Reader | Pass |
|---|---|
| Desktop | 18 minutes (`DESKTOP_PASS_EVERY_S`) |
| Headless | 72 minutes (`HEADLESS_PASS_EVERY_S`) |
| Transcripts | 6 minutes (`TRANSCRIPTS_PASS_EVERY_S`) |
| Board in memory | 12 minutes (`BOARD_PASS_EVERY_S`) |

The cost: an answer can be as old as its pass, so a session that ends is cleared later. To undo it, lower a constant.

### Owner answers

- The readers are asked in order: desktop, headless, a board, each owner command. The first `no` keeps the item. `Over` needs a `yes` and no `no`. A reader that cannot be loaded never makes an item removable.
- A missing library, file or table keeps every item.
- An owner command gets the item's path as its last argument and 10 seconds. A failure keeps the item. `owners/command.rs` starts the owner command, `gitcli.rs` starts git (read subcommands only) and `notify.rs` starts `osascript` with fixed words to show a notice; these are the only three files that start a program. The loop also asks `/bin/launchctl list` through `owners/command.rs`, once a look and only when a process rule or `dead-test-runs` would act: a running job, or a process under one, is kept, and so is every process when launchd gives no answer. The label in a process's environment is not used: children inherit it.
- Board files are read only, through the system `libsqlite3`, loaded with `dlopen`. No row is kept, only a hash of each id. The file is opened with a 64 KiB page cache and no memory map (`PRAGMAS` in `sys/sqlite.rs`), because the library's default cache is 2000 pages and a board file is read once. The hashes stay between looks with a stamp of each file (its size and change time, the change counter in its header, and the size and change time of its write-ahead log, `file_stamp` in `owners/board.rs`); a look that finds the same stamps reads no file, and a stamp that cannot be read reads the rows. The process look (the rules `gone-job-app` and `quiet-headless-job`) reads the boards the same way, into hashes (`BoardOwner::from_files`), and the rules share that one answer: no step of a look holds the rows of a board, or copies them.

### Same-choice compare

The Node engine saves the facts of each item it judges (`choice-facts.jsonl` in the settings folder, `src/choices.mjs`): every removed folder and stopped program, and one kept item in 50. A line holds the kind, the last part of the name, whether the owner could be read, the owner's state, the number of the judge question that kept the item, and Node's verdict. It holds no transcript text and no full path, and it stays on the Mac. The facts roll at 5 MB and the Rust answers at 2 MB, each with one old file, so all four stay far under 20 MB.

`rust/src/choice.rs` judges the lines it has not judged, once a minute (also from the walk's rest, so a long first walk does not hold it), from the facts alone, and appends its verdict to `choice-rust.jsonl`. A pass drains the whole backlog in one read of the facts, writing at most 2,000 verdicts at a time, and stops after 1.5 s of wall time; the next pass goes on from the last verdict. It reads no folder, starts no program and acts on nothing. The cheap questions (owner readable, owner alive, an app's own name, a system process) are answered again from their facts; the costly ones (changed lately, in use, unsaved work, protected, safe to touch) cost Node a disk read, a git run or a process list, so their answer is the fact.

The hourly job of the Node engine pairs the two files by id and writes one line for each item to `results.jsonl` (`src/results.mjs`, 60 days): group `folder-removed`, `folder-kept`, `program-stopped` or `program-kept`, `real`, `same`, and `fault` when Rust would clear or stop what Node kept. About 5 programs are stopped in 6 hours, so made-up programs (`real: false`) fill `program-stopped` up to 30 readings; the other groups hold real items only. The compare reads two files and walks no folder.

### Look keeps of a large cache

A walk that does not own `cache.json` reads the look keeps from its first line. When the first line holds more than 256 keeps (`MANY_KEEPS` in `run.rs`), the walk first reads the verdict lines once, keeping only the numbers its candidates' verdicts name, and makes only those keeps; the other places stay empty. A keep nobody names is never held.

### Full-miss question

A question about a path that no transcript names reads every transcript, the costliest question of the headless reader. `Transcripts::limit_misses` allows one such look for a path in each `FULL_MISS_GAP_S` (one walk pass). A second question inside the gap answers "named", which keeps the item. A keep is the safe side.

The full look also fills a fixed 8 KB filter of the hash of every name any transcript holds (`Cover`), reading the transcripts a later question would leave out (a skipped one) as well. While the file stream stays in step, a later question for another path folds in only the files the stream named, then looks the name up: a name the filter lacks is named by no transcript, so the answer is "not named" with no other read. A name it holds, lost events, or a question that reaches further back than the look that built it, make a full look. The filter only grows, so it can answer "maybe" wrongly, never "no". The full look keeps, for each transcript written in the last half hour (`RECENT_EMPTY_MS`), where its read stopped, even when it names nothing. The repeat look after the gap then reads only the lines the stream named as appended, not the whole transcript from its start.

When a project folder comes or goes during the gap, the history folder's own print changes. The repeat look then reads that folder once and opens only the new folders and the ones the stream named; every other folder the list holds is trusted with no `stat`.

### Transcript reader

- The folder tree is kept on disk and mapped read only. Paths are built when a question walks the tree, and are not kept.
- What is kept between looks is keyed by a 64-bit hash of the path, never by the path as text.
- With the event stream on, a look trusts every part of the list that the stream did not name. Lost events make the next look check everything.
- The kept time and size of each transcript lie in one flat table (16 bytes a slot, nine tenths full; a size past 4 GB is not kept and is read again each look), sized once for the transcripts a full look will visit, so a table never grows by a move of the whole table. A full look keeps no second copy of them.
- What a look read of a transcript (the names it holds) has a share of 256 KB (`MENTIONS_MAX_BYTES`): transcripts written in the last half hour may use all of it, the rest only half. Past it a transcript is read again by the next full look; a keep is never lost, only a read repeated.
- A look that opened or read 256 folders or transcripts gives the allocator's free pages back to the system (`give_back_memory`).
- Each look also gives them back when it ends. The read buffer and the line buffer of a transcript read are kept for the next transcript, not made again for each of tens of thousands. The chunk list is cut to its length after each walk. A chunk record is 16 bytes (the bytes of a chunk read again live in a side list). The kept time and size of a transcript within one look take 8 bytes, the time rounded up to a second, so a look reads one transcript more at a boundary, never one less.

### Process reads

- The walk's judge lets go of its look and of its per-process reading table when the walk ends (`Judge::end`), so the process list is not held between two walks and does not add to the peak of the transcript turn that follows. The next walk reads every process again once.
- The list of process ids once for each pass (`proc_listpids`), then one `sysctl KERN_PROC_PID` record for each id, handed on at once and never held as a table: the whole `KERN_PROC_ALL` table is 648 bytes a process, which raised the loop's peak footprint by about 0.4 MB. Footprint, path, open files and command line are read only for a process a question needs, because the cost is one system call for each process or file.
- What a process showed is kept under its pid and start time, which name one process for good. A known process is read again about once an hour.
- The kernel refuses reads of another owner's processes. A refused read keeps the folder as in use.
- Struct offsets are checked by tests against a real process, not trusted.

### Plain-copy keying starts no git

The Rust loop keys a plain copy (a folder with no `.git`) by the top-level names of each known repository's remote default branch. It reads them from the `.git` folder itself (`gitobj.rs`: `origin/HEAD`, else the newest remote ref, then the commit's tree), the same answer as `git symbolic-ref`, `for-each-ref` and `ls-tree` in `src/worktrees-find.mjs`. Finding starts no program. A tree this reader cannot read gives no names and finds no copy; it never judges one. Judging a copy that was found does start git: `gitcli.rs` (the second file `tests/no_harm.rs` allows to start a program, read subcommands only) answers the three questions of the plain-copy judge in `plaincopy.rs`, and the loop's judge (`lookread.rs`) sends a `plain-copies` folder to it once the walk has named the known repository the copy matches. Git is asked only when every cheaper question of the copy has passed. The first copy of a repository that reaches git makes one start: `git log` over the remotes that still exist (read from the repository's own config file), held as a map of tree to commit (at most 60,000 commits for a repository and 120,000 for all, dropped at each walk). Every other copy of that repository is answered from the map and starts nothing; a repository the map cannot hold or read is asked copy by copy. A keep that git's answer gave (no match, or no remote that still exists) is held by the verdict index like an unchecked checkout, so a walk over the same unchanged tree starts no git.

### What one walk turn holds at once

A turn drops each part's memory before the next part starts. The plain-copy finder holds no list of the plain folders: it reads each folder as the walk meets it and matches a group at a time (at most `GROUP_COPIES` copies or `GROUP_NAMES` names in `find.rs`), and it reads a pack's index file in small pieces, never whole (`Idx` in `gitobj.rs`). The walk's candidates are held as 8-byte keys, a 62-bit hash of the path and the number of the rule that found it (`candset.rs`), not as paths: a home folder holds tens of thousands of session scratch folders, and their paths were the largest part of the turn. The plain copies are kept as one 8-byte key each (`plainset.rs`: a 48-bit hash of the path and the number of the repository it copies), never as paths: a home folder holds about 120,000 of them, and their paths held about 30 MB. The finder writes each copy to `walk-found.list` as its group is matched, the file is read back into the key set, and the paths come from the file again when the copies are asked; the set is also the candidates of rule 0 (`candset.rs` holds no second key for them). The other folders found beside a repository (worktrees) are kept packed; the scratch folders and the folders of the three temp rules (`foldwalk.rs`: `temp-entries`, `private-tmp-folders`, `no-rule-folder`) are listed again when they are asked (`each_again` takes the same window of the user temp folder). The judge's keeps are held for reuse between walks up to `KEPT_AT_MAX` (4,096): past it a kept folder is judged again at the next walk, a cost in time, never a change of verdict. The cache file is read a line at a time, and the candidates a line names are judged as it is read, so no verdict is held for later. The Rust loop that owns the file still lists every candidate before it asks. `rust/tests/plain_walk_heap.rs` bounds the finder, and `rust/tests/full_turn_peak.rs` runs two full passes over the shape of the dev Mac's real folders (1.2 million folders, 190,000 candidates of which 120,000 are plain copies, a 9 MB `cache.json`; the first after a start, then a later one) and fails when the `full-pass` footprint of either is over 5 MB. The same test also plants a board records file named in `settings.json`, session records, a replay of 9,000 changed folders and transcripts that hold lines, and runs a third pass, the first after a restart; all three passes must be within 5 MB. The folders a replay names are held as one text of paths and a sorted list of their hashes (`NamedSet` in `finds.rs`), never as separate strings: they stay held until the walk's finder list is brought up to date. The finder keeps the top-level names it asked of each repository in one run of hashes with a place for each repository, not one vector for each (`TopsMemo` in `find.rs`). When the Node engine owns the cache, the keeps a walk judged go to a spool file beside it as they come (`Spool` in `cachefile.rs`, a few hundred held at a time), and the rewrite copies that file after the kept verdicts; a small filter says which of the file's verdicts the spool replaces, and a wrong yes only costs that verdict, judged again at the next walk. The walk of a temp entry holds only its folders still to be read, never its files (`walk_entry` in `temprules.rs`).

The first line of the cache file is megabytes of the Node engine's own records on a home folder. The engine checks its format by reading only the first member, steps over the rest of the line and never holds it as text or as a tree; a rewrite copies it to the new file in pieces. `rust/tests/cache_head_heap.rs` bounds the read and the rewrite. The named owners at start read the board file one row at a time into hashes (`BoardOwner::from_files`), as the look does, never as a list of rows. The desktop session reader keeps each record as hashes of its path keys, its folders above them and its ids, and tables of sorted hashes; the text a short number is asked with is read from the records again when a short number is asked.

The `mb` of a `full-pass` line is the highest footprint of that pass only: the loop starts a new footprint interval (`proc_reset_footprint_interval`) before the walk and reads the interval's highest (`ri_interval_max_phys_footprint`) after it, so a pass after a larger one reads lower. A walk that does not own `cache.json` counts a keep an earlier walk made as cached, not as judged.

### Session scratch folders get a removal verdict

`copyrules.rs` ports the own checks of the `session-scratch` rule (the `scratch` kind of `src/judge.mjs`): plain folder, readable session records, owner asked with the folder name as session id, one walk (a finished session lets it go at once, any other must be unchanged since the idle backstop), nothing uses it, file flags. A git checkout or bare repository inside the folder keeps it: its unsaved-work check is not ported to this rule. The `worktrees` and `plain-copies` kinds are ported in `foldrules.rs` and `plaincopy.rs`; the plain-copy judge starts git only through `gitcli.rs` (see above). A `Remove` is only an answer; `clean.rs` acts on it.

`foldwalk.rs` adds three more rules to each walk's candidates (numbers 3 to 5 in `candset.rs`): `temp-entries` (the entries of the user temp folder, at most `PER_PASS` unlisted names a walk), `private-tmp-folders` (the folders of this user in `/private/tmp`) and `no-rule-folder` (each folder right inside a backstop root that no other rule found: the temp folder, Claude's scratch folder and each walk root that is no checkout). Each is judged on the walk's look; `judge_temp_asked` in `lookread.rs` runs the temp checks, and a temp entry that holds a git checkout is kept. A `Remove` goes to `act_removes` with its rule, as for the other folder rules. `tests/folder_rules_walk.rs` runs one walk with acts on over a finished and a live item of four rules.

`clones.rs` holds the `temp-clones` rule's finder and judge, which the loop does not ask (see below). It finds each git clone (a folder with a `.git` folder) inside the scratch root, `/private/tmp` and the user's temp folder, at any depth up to 6 and 20000 folders per root, and never looks inside a clone. The judge applies the checks in the Node order (plain folder, place, quiet for 3 hours, in use, then the saved-work checks). The saved-work checks start git only through `gitcli.rs` (`clone_keep`), with the same keep reasons as `src/judge.mjs`; a git that cannot answer keeps the clone. A clone whose remote is a folder on this Mac is asked of that source folder itself, by a git started in the source (`rev-list` of the clone's ref tips `--not --branches --tags`), at the time of the check: a source that is gone, no repository, set to run a command, temporary (inside a clone root or a factory folder), or borrowing from the clone keeps it. `tests/clone_cases.rs` runs the shared cases of `test/cases/folders-clones.json` against real clones.

The loop asks `playwright-browsers`, `module-caches`, `test-folders`, `closed-ticket-folders` and `finished-board-runs` through `extrarules.rs`. The repositories are searched once for all the rules that need them. The two board rules answer the owner questions of the folder judge. Three folder rules are not asked, so the Rust engine keeps what only they would remove (`foldrules::NOT_ASKED`): `temp-clones` (its search reads the temp folders whole on each walk, for too little found), `claude-vm-images` (Node's never-reached list holds its folder, app data, and it is not shown that the image holds only files the app can download again) and `listed-run-folders` (no walk lists its folders).

### Files the Rust engine may write

- Only its own lock and state files (`rust-spell.json`, `cache.json`, the transcript history list, the scratch numbers read from transcripts, `walk-big.list`, `walk-replay.bin`, `walk-index.list`, `walk-found.list`, `status-sizes.txt`, `rust-alarms.json`, `rust-removals.json`, `rust-walk.json`), each written by one source file that `rust/tests/no_harm.rs` allows:
  - The eight state files go through one function, `rust/src/replace.rs`: a temporary file and a rename that leaves no temporary file when a write fails. Node keeps its own `spell.json`, `walk-big.list` holds the counts of the roots past the walk's cap, `walk-replay.bin` (owner only) holds the event id the last walk is good for, with its roots, `walk-index.list` (owner only) the keeps the judge is not asked for again until due, and `walk-found.list` (owner only) the repositories and plain copies of the last look for them.
  - `choice-rust.jsonl` is appended to, not renamed over; only its roll to `choice-rust.old.jsonl` is a rename.
  - The commands write `metrics` and `ended/<pid>` in place, with no temporary file or rename, and remove `metrics-id` and `halt`.
  - `results.jsonl` is appended to, one `full-pass` line for each full walk (`fullpass.rs`, `docs/telemetry.md`); it is never rewritten by Rust.
  - The lock and the report (`rust-report.json`) are not renamed over either.
  - `results.jsonl` also gets the hourly `planted-kept` line from `rust/src/plantedkept.rs`, through the same append function (`fullpass::append_line`). The engine plants three items it must keep in its own `planted-kept/` folder of the settings folder (a live folder, a recent folder, and its own process), looks at them again, and adds one line with `planted`, `lost`, `update` and `hot` (`fault` when `lost` is above 0). The hour is read from the last Rust line of the check in the file, so a restart skips and doubles no hour. `update` is true when an `update` line followed the last check, `hot` when the loop saw the Mac hot since then. It never touches a real item. The Node canary idles while the setting says rust (`src/daemon.mjs`), so no line is written twice.
- `rust-walk.json` (`rust/src/walkmark.rs`, through `replace`) holds `{pid, walkSince}` from the start of each full walk until its end, then `{pid}`. The update job leaves a Rust engine that records a walk under 60 minutes old running (a full pass takes about 24 minutes) and restarts it once after the walk ends or the limit passes.
- `rust-removals.json` (`rust/src/removalcheck.rs`, through `replace`) keeps the removed folders and ended programs that wait for their second look, and the hour's counts, across a restart; at most 2,000 wait, and each leaves 10 minutes after its act. The look is one look at that time (never a watch in between): a folder at the same path made or changed since its removal is a fault, and a program with the same command started since its stop is a fault only when its parent is a live process other than launchd. The process list is read only when an ended program is due. `results.jsonl` gets the hourly `removals` line and each fault line (`"engine":"rust"`, counts and rule names only, no path) through the same append function, only while the setting says rust; the Node check writes its own lines while it says node.
- `rust-transcripts.answers` holds, for each transcript read, the hashed path, the place the read stopped, a mark of its inode and the 64 bytes before that place, and the scratch numbers named. A row answers after a restart only while the mark still matches and the file is no shorter; a row another build wrote is read again; a row no look used for 30 days leaves the file. A kept row never lets a folder go alone: just before a session scratch folder `s/<number>` goes, a look that used one lets the rows go, keeps the folder, and the next walk reads those files in full.
- `rust-alarms.json` (`rust/src/alarms.rs`, through `replace`) keeps what the three stop notices need across a restart: the last walk end, the last removal, since when the disk has been under its mark, the last 10 start times and which notices were shown. One notice comes when no walk has ended for 3 planned intervals, one when the disk stays under its mark and walks end but remove nothing for 6 hours (it names the three largest reasons for keeping), and one when the engine started 3 times in an hour. Each comes once until its fault ends. `rust/src/notify.rs` shows it through `/usr/bin/osascript` with the words as arguments, and shows none in a test run (`cargo test`, `node --test`, `SWARMJANITOR_NO_REAL_NOTIFY=1`) or in a run with a turn count.
- The `start` line's `preview` is true only while `settings.json` does not name rust (the cleaner acts on the same reading). The `walk` line also holds `ms` (the time the walk took), `peakBytes` (the process's peak footprint), `memoryPressure` (`normal`, `warn`, `critical` or `unknown`, as the loop last read it), `removed` (the acts the walk did) and `build` (the engine's version).
- `api.sock` is made and removed by `rust/src/sys/apisock.rs`, only while `settings.json` says rust (see "The API on the socket").
- `status.json` is written by `rust/src/status.rs` through `replace`, after each full walk, in the format of `src/status.mjs` (`at`, and for each agent, session and kind the `counts`, the listed paths of each state, `bytes` and `sized`, and `bytesOf: "listed"`, which says `bytes` sum the listed folders only so the space check compares a row by its listed folders), only while `settings.json` says rust, read again at the write; Node writes it while the setting says node. The walk adds each folder as the judge answers it (a folder the cache answers with a keep counts as kept) and holds only counts, at most 20 paths a state of a row, at most 200 paths of a state in all and at most 200 rows with a per-folder session (the sessions past that share one row named `other sessions`; the fixed names `shared` and `other tool` never count against it): it never holds the list of folders. At the write it sizes the listed folders of all four states (clearable too, as the space check requires every state) by `du`'s rule (`clean::tree_bytes`) for at most 300 ms; one past that stays unsized, so `bytes` and `sized` are then partial and a reader gives no left-alone number. A size taken stays in the engine's memory and in `status-sizes.txt` of the settings folder (one line each: time, bytes, path; written through `replace`, read again at each write) for 6 hours, so the next walk, even after a restart, goes on from it and the listed folders are all sized after a few walks.
- A walk that does not own `cache.json` makes the rules part of its look print as the owning loop does (`rules.json` and the boot minute, `node_equal_rules_json`), so a look keep the Node engine wrote is answered.
- `cache.json` is written by the engine that `settings.json` names: Node saves it only while the setting does not say rust, and the Rust loop writes it only while the setting says rust, read again at each write. `--own-cache yes` is an extra veto: without it the Rust loop never writes.
- The cache is read and rewritten a line at a time, and is never held whole.
- A folder's print in the cache is `mtimeMs:ctimeMs:ino`, the order of `folderPrint` in `src/rules.mjs`. A print in another order matches nothing.

### The API on the socket

While `settings.json` says rust, the Rust loop answers the app's whole API (`docs/api/openapi.json`, all 11 paths) on `api.sock` in the settings folder, mode 0600; while it says node, the Node engine does. The engine that cleans owns the socket: each reads the setting again about once a second, opens the socket when it is the one named and closes it when it is not. A start finds a live socket by connecting to it and leaves it alone; it removes only a stale file, and a close removes the file only while it is the one this engine made (`rust/src/sys/apisock.rs`).

- The API runs in the loop's own thread, with no thread or crate added: the loop waits for the listener with `poll` in place of its one-second sleep, answers one connection at a time, and closes it after the answer (`connection: close`). In a walk's rest it reads only when the footprint plus the 2.0 MB share above stays under the bar, and otherwise it sleeps as before.
- Answers come from the files Node reads: `status.json`, `report.json`, `history.jsonl` and the engine logs (`engine.log`, `rust.log` and their `.1`). The log reader keeps a compact record of each act (hashes and small indexes, never the paths), pages `cleared` one page at a time and keeps the answers that come from the logs until a file stamp or the minute changes.
- `POST /v1/run` asks the loop for one pass; the loop starts it at its next turn, and answers 409 `running`, or 202 `waits` while the Mac is hot, as Node does.
- `test/_lib/contract-cli.mjs` and `rust/tests/api_contract.rs` run the contract tests against the Rust engine on planted files and compare its answers with Node's for the same files; `test/api.test.mjs` runs them against Node.

### How the Rust engine is compared with Node

The Rust engine rewrites `rust-report.json` at most once in `REFRESH_MS` (10 s), and the Node engine reads no report whose `at` is older than two probe asks (2 minutes): a dead engine is no sample. Its `own` and `programs` parts are what the Node engine's hourly `compare` line reads for the Rust side. `differs` counts the verdicts that differ from the keep Node stored for the same folder, and `diffs` lists the first 100 (item, Node's reason, Rust's verdict and reason). A folder whose print changed since Node stored its keep is a new question and never a difference. The hourly `compare` line carries the `diffs` found since the last line; an hour in which no report was read gives `differs` and `rustActs` null, never 0. The Rust job passes `--facts <install>/src/facts.json` (without it the process look keeps every process and ends no finished program) and `--roots-from-cache yes`, so it walks the roots Node keeps in `cache.json` and its verdicts meet Node's; a report of a binary from before `own` and `programs` is still read from its footprint and CPU fields. The planted-leftover test (`rust/tests/planted.rs`) runs on the Mac check of CI with the rest of `cargo test`. It plants a finished and a live item for every ported rule (process rules and folder rules alike), prints `planted-pass <rule>` for each rule that passes (the Mac job runs `cargo test` with `--nocapture` so the lines reach its log), and fails when a ported rule has no pair and is not named as not yet planted.

### How the Rust engine reaches each Mac

`swarmjanitor setup` and the update job build the Rust engine in the installed copy. With no Cargo, or when the build fails, the last good binary stays and `rust.json` says why. The Node engine never waits on it; the `engine` setting (Rust by default) picks which one cleans. The Rust engine has its own launchd job, lock (`rust.lock`) and log.

## Walk and look rules

### When the loop reads the processes

The loop's look for a walk takes its owners and settings first (the print of the look needs only whether the owners and the process list can be read, and the process list answers that with one size call). The processes themselves (the working folder and open files of each, the protected list read from the process list) are read when the first candidate folder is asked, never before. A walk whose candidates are all answered from the cache reads no process. A read is never kept from one walk to the next, because a process may move into a folder between two walks. The walk's read is not what a removal goes by: just before removals the processes, working folders, full command lines and open files are all read again, and one such read serves a batch for at most 3 s (`Judging::recheck_rule`; `freshLook` in `src/daemon.mjs`). Before any rule, a folder on the user's protected list is kept, with all inside it and what holds it.


The two scans of a candidate folder, for a git entry (`git_of_folder`) and for file flags that forbid removal (`flagged_in`), follow the same rule: the judge starts each one at the question that needs it (`Look::scan_when_asked`), never before the question. A folder kept for a live owner, an app name, a recent change or an open file is never scanned. The scratch rule scans for flags only after its own checks pass; the plain-copy rule never read the flags, so it starts no flag scan.

Command lines are never read for every process each minute: that costs more than the CPU bar. A known process is read again about once an hour.

### The backstop and the rule gate

The loop's look takes the boot time from the kernel, so the backstop is the later of the last restart and the idle days, as in Node. A boot time left at 0 keeps every folder that changed within the idle days. While the data volume is under 30 percent free, the walk's look says space is low, and as in Node the low-space idle time (a day) applies only to a folder inside a temp folder (the user temp folder, `/private/tmp`, Claude's scratch root) and to the rules of folders that can be rebuilt; any other folder keeps its idle days, and `idleDays` set in `rules.json` is never shortened. A keep found with room is then asked again. Low space is no part of the look's print. The search of a candidate folder for a `.git` entry reads it whole, however many entries or levels it has, holding only the names of the folders still to be read; a folder that cannot be read is kept, and so is one that holds a bare repository. The rule gate (`gate_folder`) lets the `no-rule-folder` verdict stand: it is no entry of `src/facts.json`, and the folder judge's own questions are its whole rule. The walk line's `keptByReason` names the rule beside each reason (`reason [rule]=count`). Three gates come before every rule, at the first look and at the recheck: the protected list, the folders no rule reaches, and, for the rules that take a folder whole for its age, a keep when it holds a temp place, a board's folder or a plain copy, or is a group folder of the scratch root. Inside a temp place the idle days of its temp rule hold too.

### The walk's tree is capped

The walker keeps a tree of at most 32,768 folders (`TREE_CAP`). Past that it lets the tree go and counts the rest folder by folder with no names kept; such a pass names every folder as changed, as a first pass does. A tree under the cap works as before.

### A root past the cap is counted rarely

This is the walk with no event stream. It walks many roots with one walker, which keeps one tree for each root under the cap (`SHELF_CAP`, 131,072 folders in all), so a timed walk repeats each root from its own tree and opens no folder that did not change. A root past `TREE_CAP` is counted at most once a week (`BIG_REPEAT`) and between counts reports its last count; the counts are kept in `walk-big.list` of the settings folder (`bigroots.rs`), so a restart does not count it again. The timed walk looks at the time of every folder of every root under the cap each time. The plain-copy finder asks each repository for its top-level names once in a walk, not once for each group of folders.

### Open files, memory and unsaved work for two process rules

The loop asks `idle-tool-servers` and `runaway-agent-command` too. Sockets and pipes of the tool servers' processes are read from libproc (`openfiles.rs`, no program started) only while the Mac is hot and two tool servers share a command line; a process the kernel refuses is left out, and the rule then ends nothing of that tree. The watch tells the loop when memory became critical (`Watch::critical_since`), and the Mac's memory is read once with `hw.memsize` and only while memory is critical. The working folder of a command found is read for that command alone, and git is asked (`GitCli::checkout_answer`, read subcommands only) only for the checkout that folder sits in. Any part that cannot be read keeps the command.

### Bulk-work rules and never-touch lists

The loop asks `lower-bulk-work`, `pause-bulk-work` and `resume-bulk-work` too, each with its own marks from `rules.json`; the shipped bulk list is empty, so each asks nothing until the user sets one. A rule is asked only while the heat suits it (hot for lower and pause, cool for resume) and a process matches its bulk list. The listening programs are read from libproc (`listeners.rs`) only then, and the working folder of a process the lower-only list names (git) is read for that process alone. Which processes a person watches in a terminal is not read, so every process counts as watched: a run is paused only when the rule's `pauseForeground` mark is true. The process act lowers (lowest priority), pauses (SIGSTOP) or resumes (SIGCONT) by the rule's act; a process already lowered by this engine is not lowered again.

A never-touch list with patterns is read with the matcher of `bulk.rs` (no `regex`), for each rule that has one. A list that cannot be read, or that is not text, keeps every process of its rule. One rule's list never keeps another rule's processes.

### The Virama actions

Eleven actions are the Virama list: end dead work, quit listed apps, lower, pause, resume, the per-kind run cap, leftover test runs, idle tool servers, the memory spell report, the hot report and the runaway command (`virama.rs`). Each one calls `virama::note` where the loop really does it, and the drill of `chk_virama.rs` plants all eleven, runs the loop over them with a recording system and names any action the loop did not reach; an action with no caller in the loop fails it (`tests/virama_parity.rs`). The hourly `checks` program runs the same drill as `virama-parity` and adds one line to `results.jsonl`.

`quitApps` and `kindCaps` of `settings.json` are empty by default. The quit asks through `notify.rs` (one fixed `osascript` script; the name is an argument) and runs only through `Acts`, so only while the setting names rust. It happens at the second process pass of a hot spell, after the first pass ended the dead work, and never for Terminal. The cap reads runs with the matcher of `bulk.rs`, pauses every process of a run, and keeps a hold only in memory: a run paused before a restart is brought back by `resume-bulk-work` when the Mac is cool, and the cap pauses the newest again when it is over. A run a person watches in a terminal is not told apart, because the owner named the kind.
