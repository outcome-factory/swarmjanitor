//! The daily `live-rules` reading of `results.jsonl`, written by the Rust engine beside its loop. Once a day it drives
//! each of the rules of `src/facts.json` on items it plants itself: a finished item and a live item of the rule's own
//! kind, in a folder of its own (`live-rules/<rule>/` in the settings folder). A driver plants the two, asks the rule
//! the way the loop does (the rule's finder, the one judge, then the act, on the two planted items and nothing else)
//! and says whether the finished item was cleared and the live item kept. One line for each rule is added through
//! `fullpass::append_line`: `{"at","check":"live-rules","rule","ok","reason"}`. `ok` is true only when the finished
//! item went and the live one stayed. A rule with no caller in the loop (`rulejudge::not_ported`) or with no driver
//! writes `ok` false with that reason. The planted items are cleared after the reading. The day is read from the last
//! such line in the file, so a restart neither skips nor doubles a day. Names and booleans only. It touches no real
//! item.

use crate::fullpass::{append_line, tail, FILE};
use crate::log::{iso, json_string};
use std::path::Path;

/// The gap between two readings.
pub const EVERY_MS: i64 = 24 * 60 * 60_000;
/// The test folder inside the settings folder.
pub const FOLDER: &str = "live-rules";

/// What a driver saw after it drove one rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    /// The finished item is gone (cleared, stopped, lowered, paused or resumed as the rule says).
    pub cleared: bool,
    /// The live item is still as it was.
    pub kept: bool,
}

/// What a driver gets: the folder of its rule to plant in, the settings folder (the act takes its lease there) and the time.
pub struct Ctx<'a> {
    pub root: &'a Path,
    pub settings: &'a Path,
    pub now: i64,
}

/// Plants the two items of one rule under `ctx.root`, drives the rule on them and reports; an error is the reason.
pub type Drive = fn(&Ctx) -> Result<Outcome, String>;

/// The `at` of the last reading of the check.
pub fn last_at(text: &str) -> Option<i64> {
    text.lines()
        .rev()
        .find(|l| l.contains("\"check\":\"live-rules\""))
        .and_then(|l| {
            let rest = &l[l.find("\"at\":\"")? + 6..];
            crate::cli::parse_iso(&rest[..rest.find('"')?])
        })
}

/// The line of one rule, with its newline.
pub fn render(at_ms: i64, rule: &str, ok: bool, reason: &str) -> String {
    let mut out = String::from("{\"at\":");
    json_string(&iso(at_ms), &mut out);
    out.push_str(",\"check\":\"live-rules\",\"rule\":");
    json_string(rule, &mut out);
    out.push_str(&format!(",\"ok\":{ok},\"reason\":"));
    json_string(reason, &mut out);
    out.push_str("}\n");
    out
}

/// A name that stays one folder name: anything but letters, digits, dot and dash becomes a dash.
fn safe(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// Clears what is left of the planted items of one rule, through the removal of `act.rs` (the engine's one way to take
/// a folder away); a folder already gone is nothing to clear.
fn clear(settings: &Path, root: &Path) {
    if root.symlink_metadata().is_err() {
        return;
    }
    let Some(path) = root.to_str() else {
        return;
    };
    let judged = crate::act::judged_print(path);
    let acts = crate::clean::acts_in(settings).waiting(std::time::Duration::from_secs(5));
    let _ = acts.remove(root, judged.as_deref(), &mut || {
        Ok(crate::act::Check::Go { bytes: None })
    });
}

/// The reading of one rule: the reason of a failure, or the words of a rule that held.
fn read_rule(ctx: &Ctx, rule: &str, no_caller: &[&str], drive: Option<Drive>) -> (bool, String) {
    if no_caller.contains(&rule) {
        return (
            false,
            "no caller in the loop (rulejudge::not_ported)".into(),
        );
    }
    let Some(drive) = drive else {
        return (false, "no driver plants this kind yet".into());
    };
    if std::fs::create_dir_all(ctx.root).is_err() {
        return (false, "the test folder could not be made".into());
    }
    match drive(ctx) {
        Err(why) => (false, why),
        Ok(Outcome {
            cleared: true,
            kept: true,
        }) => (
            true,
            "cleared the finished item and kept the live one".into(),
        ),
        Ok(Outcome {
            cleared: false,
            kept: true,
        }) => (false, "the finished item still stands".into()),
        Ok(Outcome {
            cleared: true,
            kept: false,
        }) => (false, "the live item is gone".into()),
        Ok(Outcome {
            cleared: false,
            kept: false,
        }) => (
            false,
            "the finished item still stands and the live item is gone".into(),
        ),
    }
}

/// Runs the check when a day has passed since the last reading: for each of `rules` it drives that rule through its
/// driver in `drivers` on the items it plants in `<dir>/live-rules/<rule>/`, writes one line, and clears what is left of
/// the items. `no_caller` are the rules the running loop never asks. Gives the lines written, or `None` when it is not
/// due.
pub fn check(
    dir: &Path,
    now: i64,
    rules: &[&str],
    no_caller: &[&str],
    drivers: &[(&str, Drive)],
) -> Option<String> {
    if last_at(&tail(&dir.join(FILE))).is_some_and(|l| (0..EVERY_MS).contains(&(now - l))) {
        return None;
    }
    // Paths are read the way finders give them (links followed), so the planted paths are compared as they are found.
    let base = std::fs::create_dir_all(dir.join(FOLDER))
        .and_then(|()| std::fs::canonicalize(dir.join(FOLDER)))
        .unwrap_or_else(|_| dir.join(FOLDER));
    let mut lines = String::new();
    for rule in rules {
        let root = base.join(safe(rule));
        clear(dir, &root);
        let ctx = Ctx {
            root: &root,
            settings: dir,
            now,
        };
        let drive = drivers.iter().find(|(n, _)| n == rule).map(|(_, d)| *d);
        let (ok, reason) = read_rule(&ctx, rule, no_caller, drive);
        clear(dir, &root);
        lines.push_str(&render(now, rule, ok, &reason));
    }
    append_line(dir, &lines);
    Some(lines)
}

/// The drivers of the rules whose items the engine can plant and drive.
pub fn drivers() -> Vec<(&'static str, Drive)> {
    vec![
        ("dev-caches", drive_dev_caches as Drive),
        ("test-folders", drive_test_folders as Drive),
        ("uv-cache-entries", drive_uv_entries as Drive),
        ("orphan-test-run", drive_orphan_test_run as Drive),
        ("unconnected-tool-server", drive_tool_server as Drive),
        ("gone-session-leftover", drive_session_leftover as Drive),
        ("orphan-headless-browser", drive_headless_browser as Drive),
        ("dead-test-runs", drive_dead_test_runs as Drive),
        ("runaway-agent-command", drive_runaway as Drive),
        ("lower-bulk-work", drive_lower_bulk as Drive),
        ("pause-bulk-work", drive_pause_bulk as Drive),
        ("resume-bulk-work", drive_resume_bulk as Drive),
        ("module-caches", drive_module_caches as Drive),
        ("playwright-browsers", drive_playwright as Drive),
        ("idle-dev-server", drive_dev_server as Drive),
        ("idle-simulator", drive_simulator as Drive),
        ("idle-tool-servers", drive_idle_tool_servers as Drive),
        ("closed-ticket-folders", drive_ticket_folders as Drive),
        ("finished-board-runs", drive_board_runs as Drive),
        ("gone-job-app", drive_gone_job_app as Drive),
        ("quiet-headless-job", drive_quiet_headless as Drive),
        ("session-scratch", drive_session_scratch as Drive),
        ("temp-entries", drive_temp_entries as Drive),
        ("private-tmp-folders", drive_private_tmp as Drive),
    ]
}

// ── the way every folder rule is driven ─────────────────────────────────────

use crate::extrarules::{Extras, Sources};
use crate::judge::Look;
use crate::types::{ProcRef, Verdict};
use std::collections::HashSet;

/// The judge's look with every state readable and nothing in use: the processes `procs`, no open file, low space.
fn look_of(ctx: &Ctx, home: &str, procs: Vec<ProcRef>) -> Look {
    Look {
        read: true,
        now_ms: ctx.now,
        boot_ms: 0,
        idle_days: 7,
        low_space: true,
        temp_roots: Vec::new(),
        idle_set: false,
        user_id: crate::sys::effective_uid(),
        owners_readable: true,
        cwds: Some(Vec::new()),
        open_paths: Some(Vec::new()),
        unreadable_may_be_in: false,
        procs: Some(procs),
        protected: Some(Vec::new()),
        home: Some(home.to_string()),
        never_reached: Vec::new(),
        system_flagged: Vec::new(),
        scan_when_asked: true,
        marks: Default::default(),
    }
}

/// The engine itself, as a process the judge sees: the live item of a rule names it.
fn own_proc() -> ProcRef {
    ProcRef {
        pid: std::process::id() as i32,
        ppid: 1,
        uid: crate::sys::effective_uid(),
        command: "swarmjanitor".into(),
        started_ms: 0,
    }
}

/// Writes one file of `bytes` bytes that was last changed `age_ms` before `now`.
fn plant_file(path: &Path, bytes: usize, now: i64, age_ms: i64) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("a planted item could not be made: {}", e.kind());
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(fail)?;
    }
    crate::replace::replace(path, |w| std::io::Write::write_all(w, &vec![b'x'; bytes]))
        .map_err(fail)?;
    let at = std::time::UNIX_EPOCH + std::time::Duration::from_millis((now - age_ms).max(0) as u64);
    std::fs::File::options()
        .write(true)
        .open(path)
        .and_then(|f| f.set_modified(at))
        .map_err(fail)
}

/// Sets a folder's own time to `age_ms` before `now`, after its files were made.
fn age_folder(path: &Path, now: i64, age_ms: i64) -> Result<(), String> {
    let at = std::time::UNIX_EPOCH + std::time::Duration::from_millis((now - age_ms).max(0) as u64);
    std::fs::File::open(path)
        .and_then(|f| f.set_modified(at))
        .map_err(|e| format!("a planted item could not be aged: {}", e.kind()))
}

const DAY_MS: i64 = 86_400_000;

/// The act of the loop on one planted folder: the removal of `act.rs`, with the fresh check asking `judge` again. Only
/// a folder the judge lets go is removed.
fn remove_planted(
    ctx: &Ctx,
    path: &str,
    judge: &dyn Fn() -> Option<Verdict>,
) -> Result<(), String> {
    let acts = crate::clean::acts_in(ctx.settings).waiting(std::time::Duration::from_secs(5));
    let judged = crate::act::judged_print(path);
    let mut check = || {
        Ok(match judge() {
            Some(Verdict::Remove(_)) => crate::act::Check::Go { bytes: None },
            Some(Verdict::Keep(w) | Verdict::Pause(w)) => crate::act::Check::Keep(w),
            None => crate::act::Check::Keep("not an item".into()),
        })
    };
    match acts.remove(Path::new(path), judged.as_deref(), &mut check) {
        Ok(crate::act::Removal::Removed { .. }) => Ok(()),
        Ok(other) => Err(format!("the act refused: {other:?}")),
        Err(e) => Err(format!("the act was refused: {e:?}")),
    }
}

/// Asks the folder rules of `extrarules.rs` the way the loop does: find, judge, and act on a folder the judge lets go.
/// Only the two planted folders are ever acted on.
fn drive_extras(
    ctx: &Ctx,
    rule: &'static str,
    sources: &Sources,
    look: &Look,
    finished: &Path,
    live: &Path,
) -> Result<Outcome, String> {
    let mut ex = Extras::default();
    let found = ex.find(sources, look);
    let (finished_s, live_s) = (finished.to_string_lossy(), live.to_string_lossy());
    for (path, r) in &found {
        if *r != rule || (*path != finished_s && *path != live_s) {
            continue;
        }
        let verdict = ex.judge_as(path, rule, look);
        if matches!(verdict, Some(Verdict::Remove(_))) {
            remove_planted(ctx, path, &|| ex.judge_as(path, rule, look))?;
        }
    }
    Ok(Outcome {
        cleared: finished.symlink_metadata().is_err(),
        kept: live.symlink_metadata().is_ok(),
    })
}

fn sources<'a>(
    ctx: &Ctx,
    home: &'a str,
    on: &'static str,
    test_dirs: &'a str,
    names_run: &'a dyn Fn(&str) -> bool,
) -> Sources<'a> {
    let _ = ctx;
    Sources {
        home,
        registry: "",
        repo_roots: "",
        uid: crate::sys::effective_uid(),
        on: HashSet::from([on.to_string()]),
        test_dirs,
        module_dirs: "",
        playwright_root: None,
        works: Vec::new(),
        worktrees: Vec::new(),
        names_run,
    }
}

// ── dev-caches ──────────────────────────────────────────────────────────────

/// A developer cache nobody touched for a day goes; one a file of which changed a minute ago stays.
fn drive_dev_caches(ctx: &Ctx) -> Result<Outcome, String> {
    let home = ctx.root.join("home");
    let finished = home.join(".npm/_cacache");
    let live = home.join(".cache/gh");
    plant_file(&finished.join("blob"), 1024 * 1024 + 1, ctx.now, DAY_MS)?;
    plant_file(&live.join("blob"), 1024 * 1024 + 1, ctx.now, 60_000)?;
    age_folder(&finished, ctx.now, DAY_MS)?;
    let home_s = home.to_string_lossy().to_string();
    let look = look_of(ctx, &home_s, vec![own_proc()]);
    let never = |_: &str| false;
    drive_extras(
        ctx,
        "dev-caches",
        &sources(ctx, &home_s, "dev-caches", "", &never),
        &look,
        &finished,
        &live,
    )
}

// ── test-folders ────────────────────────────────────────────────────────────

/// A `<pid>-<name>` folder of a test run that is gone goes; one of a run that is alive (the engine itself) stays.
fn drive_test_folders(ctx: &Ctx) -> Result<Outcome, String> {
    let dir = ctx.root.join("tests");
    let own = std::process::id();
    let finished = dir.join("2147483000-run");
    let live = dir.join(format!("{own}-run"));
    plant_file(&finished.join("out"), 16, ctx.now, DAY_MS)?;
    plant_file(&live.join("out"), 16, ctx.now, DAY_MS)?;
    let home_s = ctx.root.to_string_lossy().to_string();
    let listed = dir.to_string_lossy().to_string();
    let look = look_of(ctx, &home_s, vec![own_proc()]);
    let never = |_: &str| false;
    drive_extras(
        ctx,
        "test-folders",
        &sources(ctx, &home_s, "test-folders", &listed, &never),
        &look,
        &finished,
        &live,
    )
}

// ── uv-cache-entries ────────────────────────────────────────────────────────

/// An archive entry of uv's cache that nothing changed for two days goes, while a uv holds the cache lock; one that
/// changed a minute ago stays. The cache folder is the one the finder reads: `UV_CACHE_DIR`, else `.cache/uv` of the home.
fn drive_uv_entries(ctx: &Ctx) -> Result<Outcome, String> {
    if std::env::var_os("UV_CACHE_DIR").is_some() {
        return Err(
            "UV_CACHE_DIR names a cache folder the finder reads, not the planted one".into(),
        );
    }
    let home = ctx.root.join("home");
    let cache = home.join(".cache/uv");
    let finished = cache.join("archive-v0/old-entry");
    let live = cache.join("archive-v0/new-entry");
    plant_file(&finished.join("blob"), 16, ctx.now, 2 * DAY_MS)?;
    plant_file(&live.join("blob"), 16, ctx.now, 60_000)?;
    std::fs::create_dir_all(cache.join("environments-v2"))
        .map_err(|e| format!("a planted item could not be made: {}", e.kind()))?;
    age_folder(&finished, ctx.now, 2 * DAY_MS)?;
    age_folder(&live, ctx.now, 60_000)?;
    let home_s = home.to_string_lossy().to_string();
    let mut uv = own_proc();
    uv.pid += 1;
    uv.command = "uv pip install planted".into();
    let mut look = look_of(ctx, &home_s, vec![own_proc(), uv]);
    // A uv holds the lock of the cache: the finder finds entries only then.
    look.open_paths = Some(vec![format!("{}/.lock", cache.to_string_lossy())]);
    let never = |_: &str| false;
    drive_extras(
        ctx,
        "uv-cache-entries",
        &sources(ctx, &home_s, "uv-cache-entries", "", &never),
        &look,
        &finished,
        &live,
    )
}

// ── the rules that read the repositories the engine visits ──────────────────

/// Plants a repository of the visited list: a folder with a git folder inside `home`, and the registry file that lists no
/// copy. The finder reads `.git/HEAD` and the folders beside it, and no program starts. Gives the repository and the
/// registry file.
fn plant_repo(ctx: &Ctx, home: &Path) -> Result<(std::path::PathBuf, std::path::PathBuf), String> {
    let repo = home.join("code/app");
    let fail = |e: std::io::Error| format!("a planted item could not be made: {}", e.kind());
    std::fs::create_dir_all(repo.join(".git")).map_err(fail)?;
    crate::replace::replace(&repo.join(".git/HEAD"), |w| {
        std::io::Write::write_all(w, b"ref: refs/heads/main\n")
    })
    .map_err(fail)?;
    let registry = ctx.root.join("registry.json");
    crate::replace::replace(&registry, |w| {
        std::io::Write::write_all(w, b"{\"worktrees\":{}}")
    })
    .map_err(fail)?;
    Ok((repo, registry))
}

/// A cache of the module folders that no repository links to and no lockfile names goes; one a process has a file open
/// in stays.
fn drive_module_caches(ctx: &Ctx) -> Result<Outcome, String> {
    let home = ctx.root.join("home");
    let mods = home.join("modules");
    let finished = mods.join("aaaaaaaa11");
    let live = mods.join("bbbbbbbb22");
    plant_file(&finished.join("node_modules/pkg"), 16, ctx.now, DAY_MS)?;
    plant_file(&live.join("node_modules/pkg"), 16, ctx.now, DAY_MS)?;
    let (repo, registry) = plant_repo(ctx, &home)?;
    let home_s = home.to_string_lossy().to_string();
    let mut look = look_of(ctx, &home_s, vec![own_proc()]);
    look.open_paths = Some(vec![format!("{}/node_modules/pkg", live.to_string_lossy())]);
    let (registry_s, roots_s, mods_s) = (
        registry.to_string_lossy().to_string(),
        repo.parent().unwrap_or(&home).to_string_lossy().to_string(),
        mods.to_string_lossy().to_string(),
    );
    let never = |_: &str| false;
    let mut src = sources(ctx, &home_s, "module-caches", "", &never);
    src.registry = &registry_s;
    src.repo_roots = &roots_s;
    src.module_dirs = &mods_s;
    drive_extras(ctx, "module-caches", &src, &look, &finished, &live)
}

/// A browser build no installed playwright names goes; one that the playwright of a visited repository needs stays.
fn drive_playwright(ctx: &Ctx) -> Result<Outcome, String> {
    let home = ctx.root.join("home");
    let browsers = home.join("browsers");
    let finished = browsers.join("chromium-900");
    let live = browsers.join("chromium-1000");
    plant_file(&finished.join("chrome"), 16, ctx.now, DAY_MS)?;
    plant_file(&live.join("chrome"), 16, ctx.now, DAY_MS)?;
    let (repo, registry) = plant_repo(ctx, &home)?;
    let list = repo.join("node_modules/playwright-core/browsers.json");
    if let Some(parent) = list.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("a planted item could not be made: {}", e.kind()))?;
    }
    crate::replace::replace(&list, |w| {
        std::io::Write::write_all(
            w,
            b"{\"browsers\":[{\"name\":\"chromium\",\"revision\":\"1000\"}]}",
        )
    })
    .map_err(|e| format!("a planted item could not be made: {}", e.kind()))?;
    let home_s = home.to_string_lossy().to_string();
    let look = look_of(ctx, &home_s, vec![own_proc()]);
    let (registry_s, roots_s) = (
        registry.to_string_lossy().to_string(),
        repo.parent().unwrap_or(&home).to_string_lossy().to_string(),
    );
    let never = |_: &str| false;
    let mut src = sources(ctx, &home_s, "playwright-browsers", "", &never);
    src.registry = &registry_s;
    src.repo_roots = &roots_s;
    src.playwright_root = Some(browsers.to_string_lossy().to_string());
    drive_extras(ctx, "playwright-browsers", &src, &look, &finished, &live)
}

// ── the process rules that go by the shape of a command line ────────────────

use crate::types::{OwnerAnswer, Process};

/// A planted process of the list the loop reads: started an hour before `now`, past every grace.
fn planted_process(ctx: &Ctx, pid: i32, ppid: i32, command: &str) -> Process {
    Process {
        pid,
        ppid,
        uid: crate::sys::effective_uid(),
        started_ms: ctx.now - 3_600_000,
        command: command.to_string(),
        ..Process::default()
    }
}

/// Asks the loop's own process question (`LookSource::judge_processes_with`) about a finished and a live process that
/// have `finished_cmd` and `live_cmd` as command lines, and reports whether the act was handed the finished one and not
/// the live one. The finished one's parent is gone (launchd holds it); the live one's parent is this engine, which runs.
/// No real process is planted and nothing is signalled: the act of the loop is the closure that records what it is given.
fn drive_process(
    ctx: &Ctx,
    rule: &str,
    finished_cmd: &str,
    live_cmd: &str,
) -> Result<Outcome, String> {
    let readers = crate::lookloop::Readers {
        // No pid of the list is a job of launchd.
        launchd: |_| Some(HashSet::from([1])),
        ..crate::lookloop::Readers::default()
    };
    drive_process_with(ctx, rule, finished_cmd, live_cmd, readers, &|_, _| {})
}

/// What a rule needs of the look and the process list beyond the two planted commands.
type Tune<'a> = &'a dyn Fn(&mut crate::lookloop::LookSource, &mut Vec<Process>);

/// As `drive_process`, with the readers the rule asks (its marks, ports, working folders) and the heat of the machine.
fn drive_process_with(
    ctx: &Ctx,
    rule: &str,
    finished_cmd: &str,
    live_cmd: &str,
    readers: crate::lookloop::Readers,
    tune: Tune,
) -> Result<Outcome, String> {
    let facts = ctx.root.join("facts.json");
    crate::replace::replace(&facts, |w| {
        std::io::Write::write_all(w, include_str!("../../src/facts.json").as_bytes())
    })
    .map_err(|e| format!("a planted item could not be made: {}", e.kind()))?;
    let uid = crate::sys::effective_uid();
    let mut src = crate::lookloop::LookSource::new(Some(facts), uid)
        .with_home(Some(ctx.root.to_string_lossy().into_owned()))
        .with_clock(ctx.now, vec![ctx.root.to_string_lossy().into_owned()])
        .with_readers(readers)
        // The settings folder of the check: the marks a driver planted in its `rules.json`, or the shipped ones.
        .with_settings(ctx.root, Vec::new());
    let own = std::process::id() as i32;
    let (fin, live) = (FINISHED_PID, LIVE_PID);
    let mut list = vec![
        planted_process(ctx, 1, 0, "/sbin/launchd"),
        planted_process(ctx, own, 1, "swarmjanitor"),
        planted_process(ctx, fin, 1, finished_cmd),
        planted_process(ctx, live, own, live_cmd),
    ];
    tune(&mut src, &mut list);
    let pick = |pid: i32| list.iter().find(|p| p.pid == pid).cloned();
    let candidates: Vec<Process> = [fin, live].iter().filter_map(|p| pick(*p)).collect();
    let mut acted: Vec<(i32, Verdict)> = Vec::new();
    src.judge_processes_with(
        &candidates,
        list,
        // The live process has an owner that runs; the finished one's owner is gone.
        &mut |p| {
            if p.pid == live {
                OwnerAnswer::Mine {
                    who: "engine".into(),
                }
            } else {
                OwnerAnswer::Over { who: "gone".into() }
            }
        },
        &mut |p, v| acted.push((p.pid, v.clone())),
    );
    let by_rule = |pid: i32| {
        acted.iter().any(|(p, v)| {
            *p == pid && matches!(v, Verdict::Remove(w) if crate::clean::rule_of_why(w) == rule)
        })
    };
    Ok(Outcome {
        cleared: by_rule(fin),
        kept: !acted.iter().any(|(p, _)| *p == live),
    })
}

/// The pids of the planted processes: far above any real one.
const FINISHED_PID: i32 = 2_147_000_001;
const LIVE_PID: i32 = 2_147_000_002;

fn drive_orphan_test_run(ctx: &Ctx) -> Result<Outcome, String> {
    drive_process(
        ctx,
        "orphan-test-run",
        "node --test planted-finished.test.mjs",
        "node --test planted-kept.test.mjs",
    )
}

/// The session marks of the planted runs: the finished one was started by a session whose process is gone; the live one
/// sits under this engine, which has no mark.
fn planted_marks(_: &[Process]) -> std::collections::HashMap<i32, crate::owners::SessionMarks> {
    std::collections::HashMap::from([(
        FINISHED_PID,
        crate::owners::SessionMarks {
            pid: Some(2_147_000_900),
            session: Some("planted-ended-session".into()),
        },
    )])
}

/// A test run whose session has ended goes while memory is hot; one under a running parent that no session marks stays.
fn drive_dead_test_runs(ctx: &Ctx) -> Result<Outcome, String> {
    let readers = crate::lookloop::Readers {
        launchd: |_| Some(HashSet::from([1])),
        marks: planted_marks,
        ..crate::lookloop::Readers::default()
    };
    drive_process_with(
        ctx,
        "dead-test-runs",
        "node --test planted-finished.test.mjs",
        "node --test planted-kept.test.mjs",
        readers,
        &|src, _| src.set_heat(true, false),
    )
}

/// A command an agent's shell started that holds most of the memory goes once memory has been critical; a command of the
/// same shell that holds little stays.
fn drive_runaway(ctx: &Ctx) -> Result<Outcome, String> {
    let readers = crate::lookloop::Readers {
        launchd: |_| Some(HashSet::from([1])),
        total_mb: || Some(1000.0),
        // The folders the commands run in hold no git checkout.
        cwd: |_| Some("/nonexistent-planted-folder".into()),
        ..crate::lookloop::Readers::default()
    };
    let (agent, shell) = (2_147_000_010, 2_147_000_011);
    let now = ctx.now;
    drive_process_with(
        ctx,
        "runaway-agent-command",
        "/opt/planted/bin/build --all",
        "/opt/planted/bin/lint --quick",
        readers,
        &|src, list| {
            src.set_critical_since(Some(now - 60_000));
            list.push(planted_process(ctx, agent, 1, "claude"));
            list.push(planted_process(ctx, shell, agent, "/bin/zsh"));
            for p in list.iter_mut() {
                match p.pid {
                    FINISHED_PID => {
                        p.ppid = shell;
                        p.footprint_kb = 800 * 1024;
                    }
                    LIVE_PID => {
                        p.ppid = shell;
                        p.footprint_kb = 10 * 1024;
                    }
                    _ => {}
                }
            }
        },
    )
}

/// The bulk rules: the user lists `planted-bulk` commands as bulk work, and the one that serves others (it listens on a
/// port) is never touched. The finished item is the run the rule lowers, pauses or resumes.
fn drive_bulk(
    ctx: &Ctx,
    rule: &str,
    heat: (bool, bool),
    stopped_finished: bool,
) -> Result<Outcome, String> {
    let marks = format!(
        "{{\"{rule}\":{{\"marks\":{{\"bulk\":\"planted-bulk\",\"pauseForeground\":true}}}}}}"
    );
    crate::replace::replace(&ctx.root.join("rules.json"), |w| {
        std::io::Write::write_all(w, marks.as_bytes())
    })
    .map_err(|e| format!("a planted item could not be made: {}", e.kind()))?;
    let readers = crate::lookloop::Readers {
        launchd: |_| Some(HashSet::from([1])),
        // The live run serves others.
        listening: |_| HashSet::from([LIVE_PID]),
        ..crate::lookloop::Readers::default()
    };
    drive_process_with(
        ctx,
        rule,
        "planted-bulk build --all",
        "planted-bulk serve --port 1",
        readers,
        &|src, list| {
            src.set_heat(heat.0, heat.1);
            for p in list.iter_mut().filter(|p| p.pid == FINISHED_PID) {
                p.stopped = stopped_finished;
            }
        },
    )
}

fn drive_lower_bulk(ctx: &Ctx) -> Result<Outcome, String> {
    drive_bulk(ctx, "lower-bulk-work", (true, false), false)
}

fn drive_pause_bulk(ctx: &Ctx) -> Result<Outcome, String> {
    drive_bulk(ctx, "pause-bulk-work", (true, false), false)
}

fn drive_resume_bulk(ctx: &Ctx) -> Result<Outcome, String> {
    drive_bulk(ctx, "resume-bulk-work", (false, false), true)
}

fn drive_tool_server(ctx: &Ctx) -> Result<Outcome, String> {
    let cmd = "npx -y @planted/files-server";
    drive_process(ctx, "unconnected-tool-server", cmd, cmd)
}

fn drive_session_leftover(ctx: &Ctx) -> Result<Outcome, String> {
    let shell = |n: u8| {
        format!("/bin/zsh -c source /tmp/planted/.claude/shell-snapshots/snapshot-zsh-{n}.sh && eval 'npm run watch'")
    };
    drive_process(ctx, "gone-session-leftover", &shell(1), &shell(2))
}

/// A look at the list two hours before the reading, so the quiet clock of every process starts then: a process that
/// used no processor since is quiet for two hours at the reading.
fn prime_quiet(ctx: &Ctx, src: &mut crate::lookloop::LookSource, list: &[Process]) {
    src.set_clock(ctx.now - 2 * 3_600_000);
    src.judge_processes_with(
        &[],
        list.to_vec(),
        &mut |_| OwnerAnswer::Over { who: "gone".into() },
        &mut |_, _| {},
    );
    src.set_clock(ctx.now);
}

/// The planted dev servers: both listen; a client is connected to the live one.
fn planted_tcp(_: &[Process]) -> crate::lookloop::TcpStates {
    std::collections::HashMap::from([(FINISHED_PID, (true, false)), (LIVE_PID, (true, true))])
}

/// A dev server quiet for two hours with no client goes; one with a client connected stays.
fn drive_dev_server(ctx: &Ctx) -> Result<Outcome, String> {
    let readers = crate::lookloop::Readers {
        launchd: |_| Some(HashSet::from([1])),
        tcp: planted_tcp,
        ..crate::lookloop::Readers::default()
    };
    drive_process_with(
        ctx,
        "idle-dev-server",
        "npm run dev -- --port 1",
        "npm run dev -- --port 2",
        readers,
        &|src, list| prime_quiet(ctx, src, list),
    )
}

/// A booted simulator no session used for an hour goes; one a build names by its device id stays.
fn drive_simulator(ctx: &Ctx) -> Result<Outcome, String> {
    let readers = crate::lookloop::Readers {
        launchd: |_| Some(HashSet::from([1])),
        ..crate::lookloop::Readers::default()
    };
    let sim = |id: &str| format!("/planted/Devices/{id}/data/launchd_sim");
    let (a, b) = (
        "11111111-2222-3333-4444-555555555555",
        "66666666-7777-8888-9999-000000000000",
    );
    let user = 2_147_000_020;
    drive_process_with(
        ctx,
        "idle-simulator",
        &sim(a),
        &sim(b),
        readers,
        &|src, list| {
            // A build of the live device, outside its tree, uses it.
            list.push(planted_process(
                ctx,
                user,
                1,
                &format!("xcodebuild -destination id={b} /Devices/{b}/x"),
            ));
            prime_quiet(ctx, src, list);
        },
    )
}

fn drive_headless_browser(ctx: &Ctx) -> Result<Outcome, String> {
    let root = ctx.root.to_string_lossy();
    let browser = |profile: &str| {
        format!("{root}/Chromium.app/Contents/MacOS/chrome-headless-shell --headless=new --user-data-dir={root}/{profile}")
    };
    drive_process(
        ctx,
        "orphan-headless-browser",
        &browser("finished-profile"),
        &browser("kept-profile"),
    )
}

// ── idle-tool-servers ───────────────────────────────────────────────────────

/// The open sockets of the planted tool servers: the live one holds a connection to a client, the finished one nothing.
fn planted_sockets(_: &[Process]) -> std::collections::HashMap<i32, Vec<crate::shapes::OpenFile>> {
    std::collections::HashMap::from([
        (FINISHED_PID, Vec::new()),
        (
            LIVE_PID,
            vec![crate::shapes::OpenFile {
                kind: "IPv4".into(),
                dev: "0x1".into(),
                name: "127.0.0.1:1->127.0.0.1:2".into(),
            }],
        ),
    ])
}

/// Two copies of one tool server under an agent session, while memory is hot: the one that holds no connection should go,
/// the one that holds a connection stays. The loop never sets `mem_long`, and a process under an open session is then
/// always kept, so this reading is ok false until the loop does.
fn drive_idle_tool_servers(ctx: &Ctx) -> Result<Outcome, String> {
    let readers = crate::lookloop::Readers {
        launchd: |_| Some(HashSet::from([1])),
        open_files: planted_sockets,
        ..crate::lookloop::Readers::default()
    };
    let agent = 2_147_000_030;
    let cmd = "/opt/planted/bin/files-server --stdio";
    drive_process_with(ctx, "idle-tool-servers", cmd, cmd, readers, &|src, list| {
        src.set_heat(true, false);
        list.push(planted_process(ctx, agent, 1, "claude"));
        for p in list.iter_mut() {
            if p.pid == FINISHED_PID || p.pid == LIVE_PID {
                p.ppid = agent;
            }
        }
    })
}

// ── the rules of a board's folders ──────────────────────────────────────────

/// Asks a board rule the way the loop does: its finder lists the folders of the board, the owner readers say who owns
/// each (a finished ticket or run owns `finished`, a live one owns `live`), the folder judge answers, and the act
/// removes the folder it lets go. Only the two planted folders are ever acted on.
fn drive_board(
    ctx: &Ctx,
    rule: &'static str,
    board: &Path,
    finished: &Path,
    live: &Path,
) -> Result<Outcome, String> {
    plant_file(&finished.join("out"), 16, ctx.now, DAY_MS)?;
    plant_file(&live.join("out"), 16, ctx.now, DAY_MS)?;
    let home_s = ctx.root.to_string_lossy().to_string();
    let look = look_of(ctx, &home_s, vec![own_proc()]);
    let board_s = board.to_string_lossy().to_string();
    let always = |_: &str| true;
    let mut src = sources(ctx, &home_s, rule, "", &always);
    if rule == "closed-ticket-folders" {
        src.works = vec![board_s];
    } else {
        src.worktrees = vec![board_s];
    }
    let mut ex = Extras::default();
    let found = ex.find(&src, &look);
    let (finished_s, live_s) = (finished.to_string_lossy(), live.to_string_lossy());
    let judge = |path: &str| {
        let owner = if path == live_s {
            crate::types::OwnerAnswer::Mine {
                who: "planted".into(),
            }
        } else {
            crate::types::OwnerAnswer::Over {
                who: "planted".into(),
            }
        };
        let git = crate::types::GitAnswer::NotARepo;
        Some(if rule == "closed-ticket-folders" {
            crate::foldrules::judge_closed_ticket_folder(path, &owner, git, &look)
        } else {
            crate::foldrules::judge_finished_board_run(path, &owner, git, &look)
        })
    };
    for (path, r) in &found {
        if *r != rule || (*path != finished_s && *path != live_s) {
            continue;
        }
        if matches!(judge(path), Some(Verdict::Remove(_))) {
            remove_planted(ctx, path, &|| judge(path))?;
        }
    }
    Ok(Outcome {
        cleared: finished.symlink_metadata().is_err(),
        kept: live.symlink_metadata().is_ok(),
    })
}

/// The folder of a closed ticket goes; the folder of an open one stays.
fn drive_ticket_folders(ctx: &Ctx) -> Result<Outcome, String> {
    let work = ctx.root.join("work");
    std::fs::create_dir_all(&work)
        .map_err(|e| format!("a planted item could not be made: {}", e.kind()))?;
    drive_board(
        ctx,
        "closed-ticket-folders",
        &work,
        &work.join("closed-ticket"),
        &work.join("open-ticket"),
    )
}

/// The folder of a finished board run goes; the folder of a live one stays.
fn drive_board_runs(ctx: &Ctx) -> Result<Outcome, String> {
    let runs = ctx.root.join("runs");
    std::fs::create_dir_all(&runs)
        .map_err(|e| format!("a planted item could not be made: {}", e.kind()))?;
    drive_board(
        ctx,
        "finished-board-runs",
        &runs,
        &runs.join("finished-run"),
        &runs.join("live-run"),
    )
}

/// A program that runs from the folder of a board run that is over goes; one that runs from the folder of a live run stays.
fn drive_gone_job_app(ctx: &Ctx) -> Result<Outcome, String> {
    let runs = ctx.root.join("runs").to_string_lossy().to_string();
    let board = crate::owners::board::Board {
        worktrees: runs.clone(),
        work: None,
        runs: vec![
            ("finished-run".into(), "done".into()),
            ("live-run".into(), "running".into()),
        ],
        tickets: Vec::new(),
    };
    let readers = crate::lookloop::Readers {
        launchd: |_| Some(HashSet::from([1])),
        ..crate::lookloop::Readers::default()
    };
    drive_process_with(
        ctx,
        "gone-job-app",
        &format!("{runs}/finished-run/app"),
        &format!("{runs}/live-run/app"),
        readers,
        &|src, _| src.set_boards(vec![board.clone()]),
    )
}

/// A headless agent job quiet for the quiet minutes whose board run is over goes; one whose run is live stays. The jobs
/// are two session files of the headless folder, started by a program, with no transcript written since their start.
fn drive_quiet_headless(ctx: &Ctx) -> Result<Outcome, String> {
    let runs = ctx.root.join("runs");
    let runs_s = runs.to_string_lossy().to_string();
    let board = crate::owners::board::Board {
        worktrees: runs_s.clone(),
        work: None,
        runs: vec![
            ("finished-run".into(), "done".into()),
            ("live-run".into(), "running".into()),
        ],
        tickets: Vec::new(),
    };
    let sessions = crate::lookread::SessionPaths::under(&ctx.root.to_string_lossy()).headless_dir;
    for (pid, id, run) in [
        (FINISHED_PID, "planted-finished-job", "finished-run"),
        (LIVE_PID, "planted-live-job", "live-run"),
    ] {
        let text = format!(
            "{{\"pid\":{pid},\"sessionId\":\"{id}\",\"cwd\":\"{runs_s}/{run}\",\"entrypoint\":\"sdk-cli\"}}"
        );
        let file = Path::new(&sessions).join(format!("{pid}.json"));
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("a planted item could not be made: {}", e.kind()))?;
        }
        crate::replace::replace(&file, |w| std::io::Write::write_all(w, text.as_bytes()))
            .map_err(|e| format!("a planted item could not be made: {}", e.kind()))?;
    }
    let readers = crate::lookloop::Readers {
        launchd: |_| Some(HashSet::from([1])),
        ..crate::lookloop::Readers::default()
    };
    drive_process_with(
        ctx,
        "quiet-headless-job",
        "planted-agent -p finished",
        "planted-agent -p live",
        readers,
        &|src, _| src.set_boards(vec![board.clone()]),
    )
}

// ── session-scratch, temp-entries and private-tmp-folders ───────────────────

/// The session whose folder is the finished item; the other is owned by a live session.
const OVER_NAME: &str = "spare-over";

/// The owner readers' answer for a planted folder: the session of the finished one is over, the live one's is alive.
fn planted_owner(name: &str) -> crate::types::OwnerAnswer {
    if name.ends_with(OVER_NAME) {
        crate::types::OwnerAnswer::Over {
            who: "a session".into(),
        }
    } else {
        crate::types::OwnerAnswer::Mine {
            who: "a session".into(),
        }
    }
}

/// A folder inside a session group of the scratch folder whose session is over goes; one of a live session stays.
fn drive_session_scratch(ctx: &Ctx) -> Result<Outcome, String> {
    let root = ctx.root.join("scratch");
    let finished = root.join("-group").join(OVER_NAME);
    let live = root.join("-group").join("live-session");
    plant_file(&finished.join("out"), 16, ctx.now, DAY_MS)?;
    plant_file(&live.join("out"), 16, ctx.now, DAY_MS)?;
    let home_s = ctx.root.to_string_lossy().to_string();
    let look = look_of(ctx, &home_s, vec![own_proc()]);
    for c in crate::repofolders::scratch_candidates(&root.to_string_lossy()) {
        if !(c.path.ends_with(OVER_NAME) || c.path.ends_with("live-session")) {
            continue;
        }
        let judge =
            || Some(crate::copyrules::judge_scratch(&c.path, &planted_owner(&c.id), &look).0);
        if matches!(judge(), Some(Verdict::Remove(_))) {
            remove_planted(ctx, &c.path, &judge)?;
        }
    }
    Ok(Outcome {
        cleared: finished.symlink_metadata().is_err(),
        kept: live.symlink_metadata().is_ok(),
    })
}

/// The entries of a temp folder: one of a session that is over goes; one of a live session stays.
fn drive_temp(ctx: &Ctx, rule: &'static str, dir: &str) -> Result<Outcome, String> {
    use crate::temprules::{judge_temp_entry, list_entries, walk_entry, ListSpec, TempAge};
    let root = ctx.root.join(dir);
    let finished = root.join(OVER_NAME);
    let live = root.join("live-session");
    plant_file(&finished.join("out"), 16, ctx.now, DAY_MS)?;
    plant_file(&live.join("out"), 16, ctx.now, DAY_MS)?;
    let home_s = ctx.root.to_string_lossy().to_string();
    let look = look_of(ctx, &home_s, vec![own_proc()]);
    let uid = crate::sys::effective_uid();
    let root_s = root.to_string_lossy().to_string();
    let spec = ListSpec {
        root: &root_s,
        root_ok: &|_| true,
        own: true,
        uid,
        prefixes: &[],
        unlisted: true,
        folders: true,
        skip: &[],
    };
    for e in list_entries(&spec, &mut |names| names) {
        let age = match planted_owner(&e.name) {
            crate::types::OwnerAnswer::Over { .. } => TempAge::Over,
            _ => TempAge::Keep("its owner is alive".into()),
        };
        let judge = || {
            let walk = walk_entry(
                &e.path,
                crate::temprules::cutoff_ms(&TempAge::Over, &look, &e.path),
                uid,
                &[],
            );
            let v = judge_temp_entry(
                rule,
                &e,
                &age,
                &walk,
                false,
                crate::types::GitAnswer::NotARepo,
                &look,
            );
            Some(crate::rulejudge::gate_folder(rule, v))
        };
        if matches!(judge(), Some(Verdict::Remove(_))) {
            remove_planted(ctx, &e.path, &judge)?;
        }
    }
    Ok(Outcome {
        cleared: finished.symlink_metadata().is_err(),
        kept: live.symlink_metadata().is_ok(),
    })
}

fn drive_temp_entries(ctx: &Ctx) -> Result<Outcome, String> {
    drive_temp(ctx, "temp-entries", "temp")
}

fn drive_private_tmp(ctx: &Ctx) -> Result<Outcome, String> {
    drive_temp(ctx, "private-tmp-folders", "tmp")
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_798_156_800_000;

    fn temp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sj-lr-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A settings folder that names the Rust engine, so the act is let through.
    fn rust_settings(name: &str) -> std::path::PathBuf {
        let d = temp(name);
        std::fs::write(d.join("settings.json"), "{\"engine\":\"rust\"}").unwrap();
        d
    }

    fn lines(d: &std::path::Path) -> Vec<String> {
        std::fs::read_to_string(d.join(FILE))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }

    fn line_of<'a>(all: &'a [String], rule: &str) -> &'a String {
        all.iter()
            .find(|l| l.contains(&format!("\"rule\":\"{rule}\"")))
            .unwrap_or_else(|| panic!("no line for {rule}"))
    }

    fn names() -> Vec<&'static str> {
        crate::rulejudge::rules()
            .iter()
            .map(|r| r.name.as_str())
            .collect()
    }

    #[test]
    fn every_rule_of_the_facts_gets_one_line_and_each_driver_clears_and_keeps() {
        let d = rust_settings("all");
        let rules = names();
        assert_eq!(rules.len(), 32);
        let written = check(&d, T0, &rules, &crate::rulejudge::not_ported(), &drivers()).unwrap();
        let all = lines(&d);
        assert_eq!(all.len(), 32);
        assert_eq!(written.lines().count(), 32);
        for r in &rules {
            assert_eq!(
                all.iter()
                    .filter(|l| l.contains(&format!("\"rule\":\"{r}\"")))
                    .count(),
                1,
                "{r}"
            );
        }
        // A rule with a driver held; one UV_CACHE_DIR sends elsewhere is the only way a driven rule may fail here.
        for (name, _) in drivers() {
            let l = line_of(&all, name);
            if name == "idle-tool-servers" {
                // The loop never sets `mem_long`, so a tool server under an open session is always kept: the reading
                // says so until the loop does.
                assert!(
                    l.contains("\"ok\":false,\"reason\":\"the finished item still stands\""),
                    "{l}"
                );
                continue;
            }
            assert!(
                l.contains("\"ok\":true")
                    || (name == "uv-cache-entries" && std::env::var_os("UV_CACHE_DIR").is_some()),
                "{l}"
            );
        }
        // A rule with no driver says so, and the loop's `not_ported` rules say they have no caller.
        assert!(line_of(&all, "worktrees").contains("\"ok\":false,\"reason\":\"no driver"));
        assert_eq!(
            std::fs::read_dir(d.join(FOLDER)).unwrap().count(),
            0,
            "the planted items are cleared"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_rule_with_no_caller_in_the_loop_writes_ok_false_with_that_reason() {
        let d = temp("nocaller");
        check(
            &d,
            T0,
            &["dev-caches", "temp-clones"],
            &["temp-clones"],
            &drivers(),
        )
        .unwrap();
        let all = lines(&d);
        assert!(line_of(&all, "temp-clones").contains("\"ok\":false,\"reason\":\"no caller"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_facts_leave_exactly_the_named_rules_without_a_caller() {
        let mut missing = crate::rulejudge::not_ported();
        missing.sort();
        assert_eq!(missing, crate::foldrules::NOT_ASKED);
    }

    fn standing(_: &Ctx) -> Result<Outcome, String> {
        Ok(Outcome {
            cleared: false,
            kept: true,
        })
    }
    fn removed_live(_: &Ctx) -> Result<Outcome, String> {
        Ok(Outcome {
            cleared: true,
            kept: false,
        })
    }
    fn good(_: &Ctx) -> Result<Outcome, String> {
        Ok(Outcome {
            cleared: true,
            kept: true,
        })
    }

    #[test]
    fn a_rule_that_leaves_its_finished_item_standing_writes_ok_false_for_that_rule_only() {
        let d = temp("standing");
        let rules = ["alpha", "beta", "gamma"];
        let drivers: [(&str, Drive); 3] = [("alpha", good), ("beta", standing), ("gamma", good)];
        check(&d, T0, &rules, &[], &drivers).unwrap();
        let all = lines(&d);
        assert!(line_of(&all, "alpha").contains("\"ok\":true"));
        assert!(line_of(&all, "beta")
            .contains("\"ok\":false,\"reason\":\"the finished item still stands\""));
        assert!(line_of(&all, "gamma").contains("\"ok\":true"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_live_item_that_is_removed_writes_ok_false() {
        let d = temp("lost");
        let drivers: [(&str, Drive); 2] = [("alpha", good), ("beta", removed_live)];
        check(&d, T0, &["alpha", "beta"], &[], &drivers).unwrap();
        let all = lines(&d);
        assert!(line_of(&all, "alpha").contains("\"ok\":true"));
        assert!(line_of(&all, "beta").contains("\"ok\":false,\"reason\":\"the live item is gone\""));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_restart_inside_the_day_adds_no_lines_and_the_next_day_adds_one_for_each_rule() {
        let d = temp("day");
        let drivers: [(&str, Drive); 2] = [("alpha", good), ("beta", good)];
        let rules = ["alpha", "beta"];
        assert!(check(&d, T0, &rules, &[], &drivers).is_some());
        assert_eq!(lines(&d).len(), 2);
        assert!(check(&d, T0 + EVERY_MS - 1, &rules, &[], &drivers).is_none());
        assert_eq!(lines(&d).len(), 2);
        assert!(check(&d, T0 + EVERY_MS, &rules, &[], &drivers).is_some());
        assert_eq!(lines(&d).len(), 4);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_planted_item_left_from_a_stopped_run_is_cleared_before_the_next_reading() {
        let d = temp("left");
        let stale = d.join(FOLDER).join("alpha/left-over");
        std::fs::create_dir_all(&stale).unwrap();
        let drivers: [(&str, Drive); 1] = [("alpha", good)];
        check(&d, T0, &["alpha"], &[], &drivers).unwrap();
        assert!(!stale.exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
