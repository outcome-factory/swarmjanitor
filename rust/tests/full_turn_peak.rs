//! A full pass of the loop on a planted home stays within the 5 MB bar (docs/rust.md). The home has the shape of the
//! dev Mac's real folders (read on 2027-01-01): 1.2 million folders, about 198,000 candidates (120,000 plain copies,
//! 66,000 folders no rule names and a few thousand session scratch folders), and a `cache.json` of about 9 MB that holds
//! a verdict for each candidate and the records of some sessions. The binary runs two full passes, and its own
//! `full-pass` lines of `results.jsonl` give the peak physical footprint of each, so the number is the one
//! `/usr/bin/time -l` shows: the first pass after a start and a later pass must both be within the bar. A Mac
//! footprint: the `mac` job of CI runs this with the rest of `cargo test`.
#![cfg(target_os = "macos")]

use std::fs;
use std::process::Command;

const BAR_BYTES: f64 = 5.0 * 1024.0 * 1024.0;
/// Folders of the walked tree, in all.
const FOLDERS: usize = 1_200_000;
/// Plain copies: folders with no `.git` two levels under the walk root, in groups of `PER_GROUP`.
const GROUPS: usize = 1_200;
const PER_GROUP: usize = 100;
/// Folders right inside the walk root that no rule names (their names start with a dot, so the plain-copy finder skips them).
const NO_RULE: usize = 66_000;
const SCRATCH_GROUPS: usize = 30;
const SCRATCH_PER_GROUP: usize = 100;
const CANDIDATES: usize = 190_000;
/// Sessions' records in the cache file, as the real file holds them.
const RECORDS: usize = 2_000;
/// Known repositories the plain copies copy.
const REPOS: usize = 20;

/// The text after `"key":` in `line`, up to the next comma or brace.
fn field<'a>(line: &'a str, key: &str) -> &'a str {
    let at = line.find(&format!("\"{key}\":")).expect(key) + key.len() + 3;
    let rest = &line[at..];
    &rest[..rest.find([',', '}']).unwrap_or(rest.len())]
}

/// One cache line: the verdicts of the folders named `names` inside `parent`, as the real file writes them.
fn verdicts(parent: &std::path::Path, names: impl Iterator<Item = String>) -> String {
    let mut line = format!("{{\"{}\":{{", parent.display());
    let mut any = false;
    for n in names {
        line.push_str(&format!("\"{n}\":[0,1798749263801],"));
        any = true;
    }
    if !any {
        return String::new();
    }
    line.pop();
    line.push_str("}}\n");
    line
}

#[test]
fn a_full_pass_on_1200000_folders_and_190000_candidates_peaks_under_five_megabytes_first_and_later()
{
    let root = std::env::temp_dir().join(format!("sj-peak-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (home, work, tmp) = (root.join("home"), root.join("work"), root.join("tmp"));
    // The user temp folder the engine walks is this empty one, never the machine's own.
    let utmp = root.join("utmp");
    fs::create_dir_all(&utmp).unwrap();
    let dir = home.join(".swarmjanitor");
    fs::create_dir_all(&dir).unwrap();
    // Known repositories with a remote branch: a folder that holds all of a repository's top-level names is a plain copy.
    for r in 0..REPOS {
        let repo = work.join(format!("repo{r:02}"));
        fs::create_dir_all(&repo).unwrap();
        fs::write(repo.join(format!("file-{r:02}.txt")), "x").unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["add", "."],
            &["commit", "-q", "-m", "first"],
            &["update-ref", "refs/remotes/origin/main", "HEAD"],
        ] {
            let ok = Command::new("/usr/bin/git")
                .arg("-C")
                .arg(&repo)
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.invalid",
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        }
    }
    let mut cache = String::from("{\"format\":4,\"records\":{");
    for r in 0..RECORDS {
        if r > 0 {
            cache.push(',');
        }
        cache.push_str(&format!(
            "\"/made/up/sessions/{r:08}-3881-4be9-883f-489857842ea7/{r:08}-19c4-4cc9-915c-991c81eab315/scheduled-tasks.json\":{{\"key\":\"1788057880989.5862:125\",\"paths\":[],\"ids\":[],\"cli\":null,\"cwds\":[],\"archived\":false,\"side\":false}}"
        ));
    }
    cache.push_str("},\"roots\":{\"at\":1,\"list\":[]},\"keeps\":[]}\n");
    // Plain copies: GROUPS groups of PER_GROUP copies, each copy holding the rest of the folders.
    let mut made = 0;
    let per_copy = (FOLDERS - NO_RULE - GROUPS).div_ceil(GROUPS * PER_GROUP) - 1;
    for g in 0..GROUPS {
        let group = work.join(format!("group-{g:04}"));
        made += 1;
        for c in 0..PER_GROUP {
            let copy = group.join(format!("copy-of-project-{c:08}"));
            fs::create_dir_all(&copy).unwrap();
            fs::write(copy.join(format!("file-{:02}.txt", g % REPOS)), "x").unwrap();
            for s in 0..per_copy {
                fs::create_dir(copy.join(format!("d{s}"))).unwrap();
            }
            made += 1 + per_copy;
        }
        cache.push_str(&verdicts(
            &group,
            (0..PER_GROUP).map(|c| format!("copy-of-project-{c:08}")),
        ));
    }
    for chunk in 0..NO_RULE / 1000 {
        for n in 0..1000 {
            fs::create_dir(work.join(format!(".spare-folder-{:08}", chunk * 1000 + n))).unwrap();
            made += 1;
        }
        cache.push_str(&verdicts(
            &work,
            (0..1000).map(|n| format!(".spare-folder-{:08}", chunk * 1000 + n)),
        ));
    }
    // The scratch root the loop reads: `<CLAUDE_CODE_TMPDIR>/claude-<uid>/<group>/<session folder>`.
    let scratch = tmp.join(format!("claude-{}", swarmjanitor::current_uid()));
    for g in 0..SCRATCH_GROUPS {
        let group = scratch.join(format!("-made-up-home-worktrees-{g:03}"));
        for s in 0..SCRATCH_PER_GROUP {
            fs::create_dir_all(group.join(format!("0f3a1c2e-7b4d-4e8a-9c1d-{g:04}{s:08}")))
                .unwrap();
        }
        cache.push_str(&verdicts(
            &group,
            (0..SCRATCH_PER_GROUP).map(|s| format!("0f3a1c2e-7b4d-4e8a-9c1d-{g:04}{s:08}")),
        ));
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
        candidates >= CANDIDATES,
        "the planted tree held {candidates} candidates: {walk}"
    );
    assert!(
        made >= FOLDERS,
        "the planted tree held {made} folders: {walk}"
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
        println!("full-pass-peak {mb} MB over {candidates} candidates and {made} folders");
        assert!(
            mb * 1024.0 * 1024.0 <= BAR_BYTES,
            "a full pass over {candidates} candidates peaked at {mb} MB: {pass}"
        );
    }
    let _ = fs::remove_dir_all(&root);
}
