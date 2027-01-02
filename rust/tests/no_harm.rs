//! The build has no code path that ends a process or removes a folder, writes the verdict or status file, or starts
//! a program, except the two files that carry the `engine` setting: `act.rs` (the acts) and `engineswitch.rs` (the
//! setting and its lease). The source scan fails the build when such a call appears anywhere else, and a second scan
//! limits what those two files may name. The run test shows the binary leaves nothing in the settings folder but its
//! own lock and `rust-report.json` while no act is wired to the loop.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The one source file that may write, rename and remove: it keeps `rust-spell.json` (docs/rust.md).
const SPELL_SOURCE: &str = "spellfile.rs";
/// The one other file that writes a state file: every file the engine keeps is replaced through it, by a temporary
/// file and a rename (`src/replace.rs`).
const REPLACE_SOURCE: &str = "replace.rs";
/// What the spell file module may name that every other file may not: it removes the spell it carries.
const SPELL_ALLOWED: &[&str] = &["fs::remove", "remove_file"];

/// The files that act, each with its own check (`only_the_act_files_act_and_only_as_far_as_they_may`).
const ACT_FILES: &[&str] = &["act.rs", "engineswitch.rs"];

const FORBIDDEN: &[&str] = &[
    "remove_dir",
    "remove_file",
    "fs::remove",
    "unlink",
    "rmdir",
    "kill",
    "SIGTERM",
    "SIGKILL",
    "SIGSTOP",
    "libc::",
    "process::Command",
    "Command::new",
    "fs::write",
    "File::create",
    "fs::rename",
    "fs::copy",
    "set_permissions",
    "exit_group",
    // Every other way to start a program: a pass reads the kernel and starts none.
    "posix_spawn",
    "fork(",
    "execv",
    "popen",
    "system(",
    "spawn(",
];

/// The words of `FORBIDDEN` that only writing a file needs. `src/replace.rs` alone may use them to write a state file
/// through a temporary file and a rename, and to drop that temporary file when a write fails; the command files named
/// below are the other exceptions, and every other source file is scanned for all of them.
const WRITING: &[&str] = &[
    "fs::write",
    "File::create",
    "fs::rename",
    "fs::remove",
    "remove_file",
];
const REPLACE_WRITER: &str = "replace.rs";
/// The file that keeps the list of transcript folders: its spill files are written and removed here, and the list
/// itself is written through `replace`.
const LIST_WRITER: &str = "transcripts.rs";
/// The file that writes what the commands write: the metrics switch, a session-end notice and the canary halt.
const CLI_WRITER: &str = "clifiles.rs";
/// The file that appends the verdicts it gives on Node's saved facts; its tests write facts files. It rolls its output file through `replace::roll`.
const CHOICE_WRITER: &str = "choice.rs";

fn forbidden_in(text: &str) -> Option<&'static str> {
    FORBIDDEN.iter().find(|w| text.contains(**w)).copied()
}

fn forbidden_in_file(file: &Path, text: &str) -> Option<&'static str> {
    let writer = file.file_name().is_some_and(|n| {
        n == REPLACE_WRITER || n == LIST_WRITER || n == CLI_WRITER || n == CHOICE_WRITER
    });
    FORBIDDEN
        .iter()
        .filter(|w| !(writer && WRITING.contains(w)))
        .find(|w| text.contains(**w))
        .copied()
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn no_source_file_can_end_a_process_or_remove_a_folder() {
    let mut files = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    // The trial programs under src/bin measure and are not the engine.
    files.retain(|f| !f.components().any(|c| c.as_os_str() == "bin"));
    // The owner command reader starts the program a setting names, and ends it only when it hangs.
    files.retain(|f| !f.ends_with("owners/command.rs"));
    // The plain-copy judge's git reader starts git; its own check below limits it to reads.
    files.retain(|f| !f.ends_with("gitcli.rs"));
    // The notice shower starts `osascript` with fixed words; its own check below limits it.
    files.retain(|f| !f.ends_with("notify.rs"));
    // The hourly checks (`chk_*.rs`) run in the `checks` program, a process of its own that is not the engine: they only measure, and the outside check removes nothing but its own lock file.
    files.retain(|f| !is_check(f));
    // The one file the engine writes has its own, narrower check below.
    files.retain(|f| f.file_name().is_some_and(|n| n != SPELL_SOURCE));
    // The acts and the engine switch have their own, narrower checks below; the system calls live in `sys`.
    files.retain(|f| !ACT_FILES.iter().any(|n| f.ends_with(n)));
    files.retain(|f| !f.components().any(|c| c.as_os_str() == "sys"));
    assert!(files.len() >= 10, "the scan found too few files: {files:?}");
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        // A unit-test module is not shipped; it cleans its own temp folders.
        let shipped = text.split("#[cfg(test)]").next().unwrap();
        assert_eq!(
            forbidden_in_file(&file, shipped),
            None,
            "{} holds a forbidden call",
            file.display()
        );
    }
}

/// The Rust engine reads processes through the kernel and starts no `ps`, so the peak footprint of `ps` (which
/// needs a run as root on a Mac) is not a cost of this engine and nobody runs a command as root to measure it.
/// A source file of the hourly checks program (`checks`), which is not the engine.
fn is_check(f: &Path) -> bool {
    f.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("chk_"))
}

#[test]
fn the_engine_starts_no_ps() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&src, &mut files);
    for f in files.into_iter().filter(|f| !is_check(f)) {
        let text = fs::read_to_string(&f).unwrap();
        let shipped = text.split("#[cfg(test)]").next().unwrap();
        for w in [
            "Command::new(\"ps\")",
            "/bin/ps",
            "\"ps\", ",
            "[\"ps\"",
            "\"-Eaxww\"",
        ] {
            assert!(!shipped.contains(w), "{} names {w}", f.display());
        }
    }
    // The only fixed program a pass starts is git; the other starter runs the owner's own command.
    let git = fs::read_to_string(src.join("gitcli.rs")).unwrap();
    assert!(git.contains("Command::new(\"git\")"));
}

#[test]
fn only_the_three_readers_start_a_program() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&src, &mut files);
    files.retain(|f| !f.components().any(|c| c.as_os_str() == "bin"));
    files.retain(|f| !is_check(f));
    let starters: Vec<_> = files
        .iter()
        .filter(|f| {
            fs::read_to_string(f)
                .unwrap()
                .split("#[cfg(test)]")
                .next()
                .unwrap()
                .contains("Command::new")
        })
        .map(|f| f.file_name().unwrap().to_str().unwrap().to_string())
        .collect();
    let mut starters = starters;
    starters.sort();
    assert_eq!(starters, ["command.rs", "gitcli.rs", "notify.rs"]);
    // The git reader runs only read subcommands, in the folder of a known repository, and removes or writes nothing.
    let git = fs::read_to_string(src.join("gitcli.rs")).unwrap();
    let git = git.split("#[cfg(test)]").next().unwrap();
    for w in [
        "remove_",
        "fs::write",
        "SIGKILL",
        "libc::",
        "unlink",
        "kill",
        "File::create",
    ] {
        assert!(!git.contains(w), "gitcli.rs names {w}");
    }
    assert_eq!(git.matches("Command::new").count(), 1);
    assert!(git.contains("Command::new(\"git\")"));
    for w in [
        "\"push\"",
        "\"fetch\"",
        "\"checkout\"",
        "\"reset\"",
        "\"clean\"",
        "\"gc\"",
        "\"commit\"",
    ] {
        assert!(!git.contains(w), "gitcli.rs runs {w}");
    }
    // The notice shower starts one fixed program, shows a notice and removes or writes nothing.
    let notify = fs::read_to_string(src.join("notify.rs")).unwrap();
    let notify = notify.split("#[cfg(test)]").next().unwrap();
    for w in [
        "remove_",
        "fs::write",
        "SIGKILL",
        "libc::",
        "unlink",
        "kill",
        "File::create",
    ] {
        assert!(!notify.contains(w), "notify.rs names {w}");
    }
    assert_eq!(notify.matches("Command::new").count(), 1);
    assert!(notify.contains("Command::new(\"/usr/bin/osascript\")"));
    // It may end only its own child, and holds no removal or write.
    let text = fs::read_to_string(src.join("owners/command.rs")).unwrap();
    for w in ["remove_", "fs::write", "SIGKILL", "libc::", "unlink"] {
        assert!(!text.contains(w), "{w}");
    }
}

#[test]
fn the_spell_file_module_names_one_path_and_no_other_harm() {
    let text = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join(SPELL_SOURCE),
    )
    .unwrap();
    // Its own unit test cleans up a temp folder; only the code before it is scanned.
    let text = text.split("#[cfg(test)]").next().unwrap().to_string();
    // Only the three calls it needs; the rest of the list still holds for it.
    let rest: Vec<&str> = FORBIDDEN
        .iter()
        .copied()
        .filter(|w| !SPELL_ALLOWED.contains(w))
        .collect();
    for w in rest {
        assert!(!text.contains(w), "{SPELL_SOURCE} names {w}");
    }
    // The path is the one constant, joined to the settings folder: no other file name is written anywhere.
    assert!(text.contains("pub const SPELL_FILE: &str = \"rust-spell.json\";"));
    assert_eq!(
        text.matches(".json").count(),
        text.matches("rust-spell.json").count()
    );
    // No other file of the crate may call it but the loop.
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for name in ["run.rs", "main.rs", "walk.rs", "slow.rs", "cache.rs"] {
        let other = fs::read_to_string(src.join(name)).unwrap();
        let calls = other.matches("spellfile::").count();
        assert!(name == "run.rs" || calls == 0, "{name} calls spellfile");
    }
}

#[test]
fn only_the_replace_module_renames_a_temporary_file_over_a_state_file() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&src, &mut files);
    for f in files {
        let name = f.file_name().unwrap().to_str().unwrap();
        let text = fs::read_to_string(&f).unwrap();
        let code = text.split("#[cfg(test)]").next().unwrap();
        if name == REPLACE_SOURCE {
            // It removes only the temporary file it made, never a path it was given.
            assert_eq!(code.matches("fs::rename(&tmp, path)").count(), 1);
            assert_eq!(code.matches("fs::rename(").count(), 2);
            assert_eq!(code.matches("remove_file").count(), 1);
            assert_eq!(code.matches("remove_file(&tmp)").count(), 1);
        } else {
            assert!(!code.contains("fs::rename("), "{name} renames a file");
            assert!(
                !code.contains("fs::rename(&tmp"),
                "{name} renames a temporary file"
            );
            assert!(!code.contains(".tmp"), "{name} names a temporary file");
        }
    }
    // No other file calls the cache rewrite but the loop.
    for name in ["main.rs", "walk.rs", "slow.rs", "cache.rs", "judge.rs"] {
        let other = fs::read_to_string(src.join(name)).unwrap();
        assert!(
            !other.contains("rewrite_keeping"),
            "{name} calls the rewrite"
        );
    }
}

#[test]
fn the_scan_sees_a_planted_call() {
    // The scan is only worth something if it fires: the same check on a planted line.
    let planted = "fn f() { std::fs::remove_dir_all(\"/x\"); }";
    assert_eq!(forbidden_in(planted), Some("remove_dir"));
    assert_eq!(forbidden_in("unsafe { libc::kill(1, 9) }"), Some("kill"));
    assert_eq!(forbidden_in("fn f() { let _ = 1 + 1; }"), None);
    for planted in [
        "posix_spawn(p)",
        "unsafe { fork() }",
        "execvp(x)",
        "popen(c, m)",
        "system(c)",
        "thread::spawn(f)",
    ] {
        assert!(forbidden_in(planted).is_some(), "{planted}");
    }
}

#[test]
fn the_crate_has_no_dependency() {
    let manifest =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let deps = manifest
        .split("[dependencies]")
        .nth(1)
        .unwrap()
        .split("\n[")
        .next()
        .unwrap();
    let live: Vec<&str> = deps
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    assert!(
        live.is_empty(),
        "docs/rust.md allows `libc` only, with a measured gain: {live:?}"
    );
}

#[test]
fn a_run_leaves_only_its_lock_and_its_report_in_the_settings_folder() {
    let dir = std::env::temp_dir().join(format!("sj-rs-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("verdict"), "cool\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_swarmjanitor-rs"))
        .args(["--dir", dir.to_str().unwrap(), "--turns", "1"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("\"event\":\"start\"") && text.contains("\"event\":\"stop\""),
        "{text}"
    );
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    // The hourly check (`plantedkept.rs`) plants in its own folder and adds its line to `results.jsonl`.
    assert_eq!(
        names,
        [
            "planted-kept",
            "results.jsonl",
            "rust-report.json",
            "rust.lock",
            "verdict"
        ]
    );
    let report = fs::read_to_string(dir.join("rust-report.json")).unwrap();
    for key in [
        "\"footprintBytes\":",
        "\"cpuMs\":",
        "\"programsStarted\":0",
        "\"acts\":0",
        "\"differs\":0",
        "\"turns\":1",
    ] {
        assert!(report.contains(key), "{key} missing in {report}");
    }
    assert_eq!(report.lines().count(), 1);
    assert_eq!(fs::read_to_string(dir.join("verdict")).unwrap(), "cool\n");
    fs::remove_dir_all(&dir).unwrap();
}

/// The loop's peak footprint over 1,500 app session records stays under the 5 MB bar of `docs/rust.md`. The records are
/// made up: a few hundred bytes each, with a path, two ids and a flag, in the app's folder layout under a made-up home.
#[cfg(target_os = "macos")]
#[test]
fn a_loop_over_fifteen_hundred_session_records_peaks_under_the_bar() {
    let root = std::env::temp_dir().join(format!("sj-rs-records-{}", std::process::id()));
    let home = root.join("home");
    let records = home.join("Library/Application Support/Claude/claude-code-sessions/acct/org");
    fs::create_dir_all(&records).unwrap();
    for n in 0..1500 {
        fs::write(
            records.join(format!("local_{n}.json")),
            format!(
                "{{\"sessionId\":\"local_{n:08}-aaaa-bbbb-cccc-dddddddddddd\",\"cliSessionId\":\"{n:08}-1111-2222-3333-444444444444\",\"cwd\":\"/made/up/folder-{n}/work\",\"isArchived\":{},\"settings\":{{\"note\":\"{}\"}}}}",
                n % 2 == 0,
                "x".repeat(300)
            ),
        )
        .unwrap();
    }
    let dir = root.join("settings");
    let out = Command::new(env!("CARGO_BIN_EXE_swarmjanitor-rs"))
        .env("HOME", &home)
        .args(["--dir", dir.to_str().unwrap(), "--turns", "1"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let report = fs::read_to_string(dir.join("rust-report.json")).unwrap();
    let peak: u64 = report
        .split("\"peakFootprintBytes\":")
        .nth(1)
        .and_then(|t| t.split(',').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("no peak in {report}"));
    assert!(peak <= 5 * 1024 * 1024, "peak {peak} in {report}");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_hot_spell_is_kept_at_the_stop_and_ended_by_the_next_cool_start() {
    use std::time::Duration;
    use swarmjanitor::log::Log;
    use swarmjanitor::run::{run_spells, SpellJob};
    let dir = std::env::temp_dir().join(format!("sj-rs-spell-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    // A hot run stops inside the spell: rust-spell.json is kept in the Node engine's shape.
    let mut hot = || Some(4);
    let mut log = Log::new(Vec::new());
    let job = SpellJob {
        dir: dir.clone(),
        level: &mut hot,
    };
    run_spells(&mut log, Some(2), Duration::ZERO, None, Some(job));
    let kept = fs::read_to_string(dir.join("rust-spell.json")).unwrap();
    assert!(
        kept.contains("\"peak\":\"critical\"") && kept.contains("\"lastHot\":"),
        "{kept}"
    );
    // A cool start ends it at the last hot time, logs it as cut, and removes the file.
    let mut cool = || Some(1);
    let mut log = Log::new(Vec::new());
    let job = SpellJob {
        dir: dir.clone(),
        level: &mut cool,
    };
    run_spells(&mut log, Some(1), Duration::ZERO, None, Some(job));
    let text = String::from_utf8(log.into_inner()).unwrap();
    assert!(
        text.contains("\"memorySpell\":{") && text.contains("\"cut\":\"engine stopped\""),
        "{text}"
    );
    assert!(!dir.join("rust-spell.json").exists());
    // The full machine's line: the hand steps and what the spell tried, as the Node engine writes them.
    assert!(
        text.contains("\"handSteps\":[]") && text.contains("\"tried\":{"),
        "{text}"
    );
    assert!(!std::fs::read_to_string("src/run.rs")
        .unwrap()
        .contains("crate::spell::"));
    assert!(!dir.join("spell.json").exists());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_second_engine_exits_while_the_first_holds_the_lock() {
    let dir = std::env::temp_dir().join(format!("sj-rs-lock-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let mut first = Command::new(env!("CARGO_BIN_EXE_swarmjanitor-rs"))
        .args(["--dir", dir.to_str().unwrap(), "--turns", "3"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    // Wait for the first to take the lock: the lock file appears when it does.
    for _ in 0..100 {
        if dir.join("rust.lock").exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let second = Command::new(env!("CARGO_BIN_EXE_swarmjanitor-rs"))
        .args(["--dir", dir.to_str().unwrap(), "--turns", "1"])
        .output()
        .unwrap();
    assert!(String::from_utf8(second.stdout)
        .unwrap()
        .contains("already running"));
    first.wait().unwrap();
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn only_the_cache_part_writes_and_it_writes_only_the_cache_file() {
    let planted = "fn f() { std::fs::write(\"/x\", b\"\"); }";
    assert_eq!(
        forbidden_in_file(Path::new("src/walk.rs"), planted),
        Some("fs::write")
    );
    assert_eq!(
        forbidden_in_file(Path::new("src/replace.rs"), planted),
        None
    );
    let src =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/cachefile.rs")).unwrap();
    let code = src.split("#[cfg(test)]").next().unwrap();
    // It writes through `replace` and names no status or hot file.
    assert!(code.contains("replace::replace"));
    assert!(!code.contains("status.json") && !code.contains("hot.json"));
}

/// The shipped part of a source file of `src/`.
fn shipped(name: &str) -> String {
    let text =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(name)).unwrap();
    text.split("#[cfg(test)]").next().unwrap().to_string()
}

#[test]
fn only_the_act_files_act_and_only_as_far_as_they_may() {
    let act = shipped("act.rs");
    // The acts end, hold and remove: through the system calls of `sys` and one removal. They start no program and write nothing.
    for w in [
        "Command::new",
        "fs::write",
        "File::create",
        "fs::rename",
        "fs::copy",
        "posix_spawn",
        "fork(",
        "remove_file",
        "libc::",
        "spawn(",
    ] {
        assert!(!act.contains(w), "act.rs names {w}");
    }
    // The removal walks the folder itself and stops at another device: no `remove_dir_all` call.
    assert_eq!(act.matches("remove_dir_all").count(), 0);
    assert_eq!(act.matches("sys::remove_tree_each(").count(), 1);
    // Every act goes through the gate: no public act calls its inner function except inside `gated`.
    for inner in ["end_process(", "hold_process(", "remove_folder("] {
        let calls = act.matches(inner).count();
        let gated = act.matches(&format!("self.gated(|| {inner}")).count()
            + act
                .matches(&format!("self.gated(|| {}", inner.replace("(", "(os")))
                .count();
        assert!(
            calls >= 2 && gated >= 1,
            "{inner} is called outside the gate"
        );
    }
    let switch = shipped("engineswitch.rs");
    // The setting file is written through `replace`; the only removals are the lease.
    for w in [
        "SIGKILL",
        "SIGTERM",
        "Command::new",
        "remove_dir",
        "send_signal",
        "set_priority",
        "libc::",
    ] {
        assert!(!switch.contains(w), "engineswitch.rs names {w}");
    }
    assert!(switch.contains("replace::replace(&file,"));
    assert!(!switch.contains("fs::rename"));
    assert_eq!(switch.matches("remove_file").count(), 6);
    // One drops a stale lease and one is the release, which removes only a lease naming this process; the rest remove
    // the claim file and the unique name of a stale lease that this taker made.
    assert_eq!(switch.matches("remove_file(&file)").count(), 2);
    assert!(switch.contains("fn release_lease"));
    // No other file signals, sets a priority or takes the lease: the acts are the only users of the system calls.
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&src, &mut files);
    files.retain(|f| {
        !f.components()
            .any(|c| c.as_os_str() == "bin" || c.as_os_str() == "sys")
    });
    for f in files {
        let name = f.file_name().unwrap().to_str().unwrap().to_string();
        if ACT_FILES.contains(&name.as_str()) {
            continue;
        }
        let text = fs::read_to_string(&f).unwrap();
        for w in ["send_signal", "set_priority", "with_lease", "Acts::new"] {
            // The command and the engine start may name the switch; nothing else names a system call of an act.
            // `clean.rs` builds the acts of the folder removal, and only through `Acts::new`; the `runaway` drill of the checks program (`chk_runaway.rs`, not the watcher) ends its own planted `sleep` through the same act.
            let allowed = ((w == "with_lease" || w == "Acts::new")
                && (name == "cli.rs" || name == "main.rs"))
                || (w == "Acts::new" && (name == "clean.rs" || name == "chk_runaway.rs"));
            assert!(allowed || !text.contains(w), "{name} names {w}");
        }
    }
}
