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
        let _ = std::fs::remove_dir_all(&root);
        let ctx = Ctx {
            root: &root,
            settings: dir,
            now,
        };
        let drive = drivers.iter().find(|(n, _)| n == rule).map(|(_, d)| *d);
        let (ok, reason) = read_rule(&ctx, rule, no_caller, drive);
        let _ = std::fs::remove_dir_all(&root);
        lines.push_str(&render(now, rule, ok, &reason));
    }
    let _ = std::fs::remove_dir(&base);
    append_line(dir, &lines);
    Some(lines)
}

/// The drivers of the rules whose items the engine can plant and drive.
pub fn drivers() -> Vec<(&'static str, Drive)> {
    vec![
        ("dev-caches", drive_dev_caches as Drive),
        ("test-folders", drive_test_folders as Drive),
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
        user_id: crate::sys::current_uid(),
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
        uid: crate::sys::current_uid(),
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
    std::fs::write(path, vec![b'x'; bytes]).map_err(fail)?;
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
    let acts = crate::act::Acts::new(ctx.settings).waiting(std::time::Duration::from_secs(5));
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
        uid: crate::sys::current_uid(),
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

    #[test]
    fn dev_caches_and_test_folders_clear_the_finished_item_and_keep_the_live_one() {
        let d = rust_settings("real");
        let rules = ["dev-caches", "test-folders"];
        let text = check(&d, T0, &rules, &[], &drivers()).unwrap();
        for l in text.lines() {
            assert!(l.contains("\"ok\":true"), "{l}");
        }
        assert!(!d.join(FOLDER).exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
