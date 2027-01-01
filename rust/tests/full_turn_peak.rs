//! A full pass of the loop on a planted home stays within the 5 MB bar (docs/rust.md). The home holds what a real Mac
//! holds: 120,000 session scratch folders, two thirds of them named by the cache file. The binary runs two full passes,
//! and its own `full-pass` lines of `results.jsonl` give the peak physical footprint of each, so the number is the one
//! `/usr/bin/time -l` shows: the first pass after a start and a later pass must both be within the bar. A Mac footprint: the `mac` job of CI runs this with the rest of `cargo test`.
#![cfg(target_os = "macos")]

use std::fs;
use std::process::Command;

const BAR_BYTES: f64 = 5.0 * 1024.0 * 1024.0;
const SCRATCH_FOLDERS: usize = 120_000;
const CACHED: usize = 80_000;

/// The text after `"key":` in `line`, up to the next comma or brace.
fn field<'a>(line: &'a str, key: &str) -> &'a str {
    let at = line.find(&format!("\"{key}\":")).expect(key) + key.len() + 3;
    let rest = &line[at..];
    &rest[..rest.find([',', '}']).unwrap_or(rest.len())]
}

#[test]
fn a_full_pass_on_120000_scratch_folders_peaks_under_five_megabytes_first_and_later() {
    let root = std::env::temp_dir().join(format!("sj-peak-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (home, work, tmp) = (root.join("home"), root.join("work"), root.join("tmp"));
    // The user temp folder the engine walks is this empty one, never the machine's own.
    let utmp = root.join("utmp");
    fs::create_dir_all(&utmp).unwrap();
    let dir = home.join(".swarmjanitor");
    fs::create_dir_all(&dir).unwrap();
    for r in 0..20 {
        fs::create_dir_all(work.join(format!("repo{r:02}/.git"))).unwrap();
        fs::write(work.join(format!("repo{r:02}/a.txt")), "").unwrap();
    }
    for p in 0..40 {
        fs::create_dir_all(work.join(format!("plain{p:02}"))).unwrap();
        fs::write(work.join(format!("plain{p:02}/b.txt")), "").unwrap();
    }
    // The scratch root the loop reads: `<CLAUDE_CODE_TMPDIR>/claude-<uid>/<group>/<session folder>`.
    let scratch = tmp.join(format!("claude-{}", swarmjanitor::current_uid()));
    let mut cache = String::from("{\"format\":4,\"roots\":{\"at\":1,\"list\":[]},\"keeps\":[]}\n");
    for g in 0..1200 {
        let group = scratch.join(format!("-made-up-home-worktrees-{g:03}"));
        let mut line = format!("{{\"{}\":{{", group.display());
        for s in 0..SCRATCH_FOLDERS / 1200 {
            let name = format!("0f3a1c2e-7b4d-4e8a-9c1d-{g:04}{s:08}");
            fs::create_dir_all(group.join(&name)).unwrap();
            if g * 100 + s < CACHED {
                line.push_str(&format!("\"{name}\":1,"));
            }
        }
        if line.ends_with(',') {
            line.pop();
            line.push_str("}}\n");
            cache.push_str(&line);
        }
    }
    fs::write(dir.join("cache.json"), cache).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_swarmjanitor-rs"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &home)
        .env("CLAUDE_CODE_TMPDIR", &tmp)
        .env("TMPDIR", &utmp)
        .args(["--dir", dir.to_str().unwrap(), "--walk-root"])
        .arg(&work)
        .args(["--turns", "2", "--walk-every", "1"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let walk = text
        .lines()
        .find(|l| l.contains("\"event\":\"walk\""))
        .unwrap_or_else(|| panic!("no walk line: {text}"));
    let candidates: usize = field(walk, "candidates").parse().unwrap();
    assert!(
        candidates >= SCRATCH_FOLDERS,
        "the planted tree held {candidates} candidates: {walk}"
    );
    let results = fs::read_to_string(dir.join("results.jsonl")).unwrap();
    let passes: Vec<&str> = results
        .lines()
        .filter(|l| l.contains("\"check\":\"full-pass\"") && l.contains("\"engine\":\"rust\""))
        .collect();
    assert_eq!(passes.len(), 2, "two full passes were expected: {results}");
    assert_eq!(field(passes[0], "first"), "true", "{}", passes[0]);
    assert_eq!(field(passes[1], "first"), "false", "{}", passes[1]);
    for pass in passes {
        let mb: f64 = field(pass, "mb").parse().unwrap();
        println!("full-pass-peak {mb} MB over {candidates} candidates");
        assert!(
            mb * 1024.0 * 1024.0 <= BAR_BYTES,
            "a full pass over {candidates} candidates peaked at {mb} MB: {pass}"
        );
    }
    let _ = fs::remove_dir_all(&root);
}
