//! A full pass of the loop on a planted home stays within the 5 MB bar (docs/rust.md). The home has the shape of the
//! dev Mac's real folders (read on 2027-01-01): 1.2 million folders, about 198,000 candidates (120,000 plain copies,
//! 66,000 folders no rule names and a few thousand session scratch folders), and a `cache.json` of about 9 MB that holds
//! a verdict for each candidate and the records of some sessions. The binary runs two full passes, and its own
//! `full-pass` lines of `results.jsonl` give the peak physical footprint of each, so the number is the one
//! `/usr/bin/time -l` shows: the first pass after a start and a later pass must both be within the bar. A Mac
//! footprint: the `mac` job of CI runs this with the rest of `cargo test`.
//!
//! The engine runs as the installed one does: its own cache on (`--own-cache yes`), the roots read from the cache
//! (`--roots-from-cache yes`), the facts file of the repository, a transcripts history of 230,000 files (the list the
//! engine keeps of it is 3.7 MB on the dev Mac), and a removals wait list at its cap. It also holds what the dev Mac's
//! first pass holds besides the tree: a board records file named in `settings.json` (read by a process of its run folders),
//! the desktop session records, about 9,000 folders changed while the engine was off (the replay of a start), and a
//! transcripts history whose files hold lines. A second start (a restart) is the third pass.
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
/// The fewest verdicts the cache file must hold (the dev Mac's holds about 90,000).
const VERDICTS: usize = 90_000;
/// Transcripts of the history folder: `HISTORY_FOLDERS` folders of `HISTORY_PER` files.
const HISTORY_FOLDERS: usize = 230;
const HISTORY_PER: usize = 1_000;
/// Items waiting for their second look in `rust-removals.json` (its cap).
const WAITING: usize = 2_000;
/// Rows of the board records file: runs, and tickets.
const BOARD_RUNS: usize = 9_000;
const BOARD_TICKETS: usize = 3_000;
/// Desktop session records, and the folders a start replays as changed.
const SESSIONS: usize = 1_500;
const CHANGED: usize = 9_000;
/// Transcripts that hold lines (of the history's files), and the lines of each.
const BUSY_FILES: usize = 2_000;
const BUSY_LINES: usize = 12;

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

/// One folder in each of `count` plain copies from the copy number `from`: a file made there is one changed folder.
fn touch(work: &std::path::Path, from: usize, count: usize) {
    for n in from..from + count {
        let copy = work
            .join(format!("group-{:04}", n / PER_GROUP))
            .join(format!("copy-of-project-{:08}", n % PER_GROUP));
        fs::write(copy.join("changed.txt"), format!("{n}")).unwrap();
    }
}

#[test]
fn a_full_pass_on_1200000_folders_and_190000_candidates_peaks_under_five_megabytes_first_after_a_restart_and_later(
) {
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
            "\"/made/up/sessions/{r:08}-4aaa-8bbb-9ccc-0ddd1eee2fff/{r:08}-4333-8444-9555-0666a777b888/scheduled-tasks.json\":{{\"key\":\"1788057880989.5862:125\",\"paths\":[],\"ids\":[],\"cli\":null,\"cwds\":[],\"archived\":false,\"side\":false}}"
        ));
    }
    cache.push_str(&format!(
        "}},\"roots\":{{\"at\":1,\"list\":[\"{}\"]}},\"keeps\":[]}}\n",
        work.display()
    ));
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
    let verdicts_held = cache.matches("\":[0,1798749263801]").count();
    assert!(
        verdicts_held >= VERDICTS,
        "the cache holds {verdicts_held} verdicts"
    );
    fs::write(dir.join("cache.json"), cache).unwrap();
    // The board records file the look reads, and the settings that name it.
    let (worktrees, board_work) = (root.join("board/worktrees"), root.join("board/work"));
    fs::create_dir_all(&worktrees).unwrap();
    fs::create_dir_all(&board_work).unwrap();
    let board_db = root.join("board/board.db");
    let sql = format!(
        "CREATE TABLE runs(id TEXT, state TEXT, note TEXT);CREATE TABLE tickets(id TEXT, stage TEXT, note TEXT);\
         WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i<{}) \
         INSERT INTO runs SELECT 'OSS-'||(i/3)||'#17987'||i||'-'||(i%7), CASE i%5 WHEN 0 THEN 'running' WHEN 1 THEN 'waiting' ELSE 'done' END, printf('%0400d',i) FROM n;\
         WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i<{}) \
         INSERT INTO tickets SELECT 'OSS-'||i, CASE i%4 WHEN 0 THEN 'running' ELSE 'done' END, printf('%0400d',i) FROM n;",
        BOARD_RUNS - 1,
        BOARD_TICKETS - 1
    );
    let ok = Command::new("/usr/bin/sqlite3")
        .arg(&board_db)
        .arg(sql)
        .status()
        .unwrap()
        .success();
    assert!(ok, "sqlite3 made no board records file");
    fs::write(
        dir.join("settings.json"),
        format!(
            "{{\"engine\":\"rust\",\"boards\":[{{\"db\":\"{}\",\"worktrees\":\"{}\",\"work\":\"{}\"}}]}}",
            board_db.display(),
            worktrees.display(),
            board_work.display()
        ),
    )
    .unwrap();
    // A process whose command names the board's run folders makes the look read the board.
    let mut sleeper = Command::new("/bin/sh")
        .args(["-c", "sleep 600", "run-in"])
        .arg(worktrees.join("OSS-1#1"))
        .spawn()
        .unwrap();
    // The desktop session records, as the app writes them.
    let records = home
        .join("Library")
        .join("Application Support")
        .join("Claude")
        .join("claude-code-sessions")
        .join("org-made-up")
        .join("account-made-up");
    fs::create_dir_all(&records).unwrap();
    let pad = "x".repeat(1_500);
    for r in 0..SESSIONS {
        fs::write(
            records.join(format!("local_{r:08x}-4aaa-8bbb-9ccc-0ddd1eee2fff.json")),
            format!(
                "{{\"sessionId\":\"local_{r:08x}-4aaa-8bbb-9ccc-0ddd1eee2fff\",\"cliSessionId\":\"{r:08x}-4111-8222-9333-0444a555b666\",\"cwd\":\"/made/up/place/repo{r}/.claude/worktrees/w-{r:06}\",\"originCwd\":\"/made/up/place/repo{r}\",\"gitAnchors\":[{{\"gitRoot\":\"/made/up/place/repo{r}\",\"trustedAt\":1794153444762}}],\"isArchived\":{},\"pendingSystemReminder\":\"{pad}\"}}",
                r % 3 != 0
            ),
        )
        .unwrap();
    }
    // The transcripts history the loop lists and keeps a list of.
    let history = home.join(".claude").join("projects");
    for f in 0..HISTORY_FOLDERS {
        let folder = history.join(format!("-made-up-home-worktrees-{f:04}"));
        fs::create_dir_all(&folder).unwrap();
        for n in 0..HISTORY_PER {
            let id = f * HISTORY_PER + n;
            fs::write(
                folder.join(format!("{id:08x}-1a2b-4c3d-8e4f-{id:012x}.jsonl")),
                "",
            )
            .unwrap();
        }
    }
    // The busiest of them hold lines: what a session said, with the folders it worked in.
    for b in 0..BUSY_FILES {
        let id = (b % HISTORY_FOLDERS) * HISTORY_PER + b / HISTORY_FOLDERS;
        let file = history
            .join(format!(
                "-made-up-home-worktrees-{:04}",
                b % HISTORY_FOLDERS
            ))
            .join(format!("{id:08x}-1a2b-4c3d-8e4f-{id:012x}.jsonl"));
        let mut lines = String::new();
        for l in 0..BUSY_LINES {
            lines.push_str(&format!(
                "{{\"type\":\"assistant\",\"cwd\":\"/made/up/place/repo{b}/.claude/worktrees/w-{b:06}\",\"timestamp\":\"2027-01-01T00:00:{l:02}.000Z\",\"message\":{{\"content\":\"edited /made/up/place/repo{b}/src/file-{l}.rs and ran cargo test in /made/up/place/repo{b} {}\"}}}}\n",
                "y".repeat(1_200)
            ));
        }
        fs::write(file, lines).unwrap();
    }
    // The removals waiting for their second look.
    let mut waiting = String::from("{\"hourAt\":1,\"n\":0,\"stops\":0,\"pending\":[");
    for w in 0..WAITING {
        if w > 0 {
            waiting.push(',');
        }
        waiting.push_str(&format!(
            "{{\"stop\":false,\"at\":{},\"rule\":\"plain-copy\",\"key\":\"/made/up/removed/folder-{w:06}\"}}",
            1798749263801i64 + w as i64
        ));
    }
    waiting.push_str("]}\n");
    fs::write(dir.join("rust-removals.json"), waiting).unwrap();

    // The engine starts well after the files were made, as the installed one does: the file event stream names no
    // folder of the planting then.
    std::thread::sleep(std::time::Duration::from_secs(30));
    // The engine was off while folders changed: its saved mark is older than their events.
    let roots = swarmjanitor::events::real_roots(vec![work.to_str().unwrap().to_string()]);
    let mark = swarmjanitor::replay::mark(&roots).expect("a mark of the walk root");
    swarmjanitor::replay::save(&dir.join(swarmjanitor::replay::STATE_FILE), &mark).unwrap();
    touch(&work, 0, CHANGED);
    let start = |turns: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_swarmjanitor-rs"));
        command.env_clear();
        // A reading of where the footprint rises: `SJ_TRACE=1 cargo test --test full_turn_peak -- --nocapture`.
        if let Some(t) = std::env::var_os("SJ_TRACE") {
            command.env("SJ_TRACE", t);
        }
        let out = command
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &home)
            .env("CLAUDE_CODE_TMPDIR", &tmp)
            .env("TMPDIR", &utmp)
            .args(["--dir", dir.to_str().unwrap()])
            .args([
                "--roots-from-cache",
                "yes",
                "--own-cache",
                "yes",
                "--no-acts",
                "yes",
            ])
            .arg("--facts")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../src/facts.json"))
            .args(["--turns", turns, "--walk-every", "1"])
            .output()
            .unwrap();
        if std::env::var_os("SJ_TRACE").is_some() {
            eprintln!("{}", String::from_utf8_lossy(&out.stderr));
        }
        out
    };
    let out = start("2");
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
    let changed = |text: &str| -> usize {
        let line = text
            .lines()
            .find(|l| l.contains("\"event\":\"replay\""))
            .unwrap_or_else(|| panic!("no replay line: {text}"));
        assert!(line.contains("\"walk\":\"replay\""), "{line}");
        field(line, "changed").parse().unwrap()
    };
    let replayed = changed(&text);
    assert!(
        replayed >= CHANGED,
        "the start replayed {replayed} changed folders"
    );
    // A restart: more folders changed while the engine was off, and its first pass goes again.
    touch(&work, CHANGED, CHANGED);
    let again = start("1");
    let again_text = String::from_utf8(again.stdout).unwrap();
    assert!(again.status.success(), "{again_text}");
    let replayed = changed(&again_text);
    assert!(
        replayed >= CHANGED,
        "the restart replayed {replayed} changed folders"
    );
    let _ = sleeper.kill();
    let _ = sleeper.wait();
    let results = fs::read_to_string(dir.join("results.jsonl")).unwrap();
    let passes: Vec<&str> = results
        .lines()
        .filter(|l| l.contains("\"check\":\"full-pass\"") && l.contains("\"engine\":\"rust\""))
        .collect();
    assert_eq!(
        passes.len(),
        3,
        "three full passes were expected: {results}"
    );
    assert_eq!(field(passes[0], "first"), "true", "{}", passes[0]);
    assert_eq!(field(passes[1], "first"), "false", "{}", passes[1]);
    assert_eq!(field(passes[2], "first"), "true", "{}", passes[2]);
    let mbs: Vec<f64> = passes
        .iter()
        .map(|pass| field(pass, "mb").parse().unwrap())
        .collect();
    for (pass, mb) in passes.iter().zip(&mbs) {
        println!("full-pass-peak {mb} MB over {candidates} candidates and {made} folders: {pass}");
    }
    for (pass, mb) in passes.iter().zip(&mbs) {
        assert!(
            mb * 1024.0 * 1024.0 <= BAR_BYTES,
            "a full pass over {candidates} candidates peaked at {mb} MB: {pass}"
        );
    }
    let _ = fs::remove_dir_all(&root);
}
