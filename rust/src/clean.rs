//! The folder removal of the Rust loop. For each folder its judge lets go, `Cleaner::remove` calls the removal of
//! `act.rs` (which takes the lease, reads the setting again, checks the print and the mount, and asks the judge once
//! more), and keeps what `src/act.mjs` and `src/report.mjs` keep: one `act` log line for each folder, and the day's sums
//! by rule in `report.json` (`dayFrom` and `acts`, with the alert times left as they were).
//!
//! The act line carries the folder's `maker` (`makers.rs`), read before the folder goes. A cloned or hard-linked
//! folder's bytes are corrected by the rise in free disk (`freedBytes` of `src/act.mjs`), and the day line comes 24
//! hours after the day began (`day_line`), as `src/report.mjs` writes it.
//!
//! The same `Cleaner` ends or holds the processes the loop's process judge picks (`act_process`): `end` for a remove,
//! `pause` for a pause, and `lower`, `pause` or `resume` for a bulk-work rule's pick, each with the `act` line of `src/act.mjs` (`freedCpuPct` included) and the day's sums.
//!
//! The loop reaches a folder `Cleaner` through a `CleaningJudge`, and a process one through the `LookJob`.

use crate::act::{Acts, Check, Ended, Held, Hold, Os, RealOs, Removal, Target};
use crate::json::{self, Json};
use crate::log::Obj;
use crate::makers::UNKNOWN;
use crate::relief;
use crate::run::Judge;
use crate::types::Process;
use crate::types::Verdict;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The file of the day's sums, in the settings folder (`reportFile` of `src/report.mjs`).
pub const REPORT_FILE: &str = "report.json";

/// One rule's sum for the day: how many it cleared and the bytes that freed.
#[derive(Debug, Clone, PartialEq)]
pub struct Sum {
    pub count: i64,
    pub freed_bytes: i64,
    /// The memory ended processes held, in MB.
    pub freed_mb: i64,
    /// The freed space whose app nothing showed; `None` for sums saved with no maker.
    pub unknown_bytes: Option<i64>,
}

/// One day: how long it lasts, as `REPORT_MARKS.dayMs`.
pub const DAY_MS: i64 = 24 * 60 * 60_000;

/// Reads the free bytes of the data volume; `None` when it cannot be read.
pub type FreeDisk = fn() -> Option<u64>;

/// What the check of a folder says, asked again at the moment of the removal.
pub type Recheck<'a> = &'a mut dyn FnMut() -> Result<Check, ()>;

/// The acts of the folder removal, in the settings folder `dir`, for a check that takes away only the items it planted
/// itself (`liverules.rs`): the same lease and the same fresh check as every removal, and no count of the report.
pub fn acts_in(dir: &Path) -> Acts {
    Acts::new(dir)
}

pub struct Cleaner {
    acts: Acts,
    dir: PathBuf,
    day_from: i64,
    sums: Vec<(String, Sum)>,
    /// `alertedAt` and `memAlertedAt` as the file held them: the alerts are not this module's.
    alerts: [Json; 2],
    free: Option<FreeDisk>,
    settle_ms: u64,
    os: Box<dyn Os>,
    /// The processes this engine lowered (pid and start time).
    lowered: HashSet<(i32, i64)>,
    /// The runs the per-kind cap paused, each by its root (pid and start time), with every process it stopped.
    cap_held: HashMap<(i32, i64), Vec<Target>>,
    /// What the relief plan holds: folders that came back or were refused for want of permission, and changing ones.
    relief: relief::State,
    /// How the last removal ended when it was refused, for the relief lists.
    refusal: Option<Refusal>,
    /// The folders of the last walk no rule matched (the day line lists the biggest).
    unmatched_folders: Vec<String>,
    /// The processes of the last look no rule matched: pid, name and memory in MB.
    unmatched_procs: Vec<(i32, String, i64)>,
    /// The removals and stops that wait for their second look, ten minutes on (`removalcheck.rs`).
    watch: crate::removalcheck::Watch,
}

/// Why the last removal was refused, as the relief lists read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    /// The system refused for want of permission: the folder is only named for a day.
    Denied,
    /// The folder changed since it was judged: it is left for an hour.
    Changed,
}

/// The most folders and processes the day line lists (`REPORT_MARKS.holders`).
pub const HOLDERS: usize = 5;

/// Reads a relief list (`[[key, at], ...]`) as `readList` of `src/relief.mjs` does; a bad entry is dropped.
fn read_list(path: &Path) -> HashMap<String, i64> {
    let mut by = HashMap::new();
    if let Some(Json::Arr(list)) = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| json::parse(&t))
    {
        for e in &list {
            if let (Some(k), Some(at)) = (
                e.arr().first().and_then(Json::as_str),
                e.arr().get(1).and_then(Json::as_int),
            ) {
                by.insert(k.to_string(), at);
            }
        }
    }
    by
}

/// The folder's size in bytes as `du` counts it: blocks of 512 bytes, links not followed, a file with several links once.
pub fn tree_bytes(path: &Path) -> Option<u64> {
    let top = path.symlink_metadata().ok()?;
    if !top.is_dir() {
        return Some(top.blocks() * 512);
    }
    let mut seen: HashSet<(u64, u64)> = HashSet::new();
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let meta = dir.symlink_metadata().ok()?;
        total += meta.blocks() * 512;
        for entry in std::fs::read_dir(&dir).ok()? {
            let entry = entry.ok()?;
            let m = entry.path().symlink_metadata().ok()?;
            if m.is_dir() {
                stack.push(entry.path());
            } else if m.nlink() <= 1 || seen.insert((m.dev(), m.ino())) {
                total += m.blocks() * 512;
            }
        }
    }
    Some(total)
}

impl Cleaner {
    /// A cleaner over the settings folder `dir`; the day and its sums are read from `report.json` there.
    pub fn new(dir: &Path, now: i64) -> Cleaner {
        let saved = std::fs::read_to_string(dir.join(REPORT_FILE))
            .ok()
            .and_then(|t| json::parse(&t));
        let num = |k: &str| saved.as_ref().and_then(|s| s.get(k)).and_then(Json::as_int);
        // A saved time after now (the clock was set back) is not kept.
        let day_from = num("dayFrom").filter(|t| *t <= now).unwrap_or(now);
        let mut sums = Vec::new();
        if let Some(Json::Obj(by)) = saved.as_ref().and_then(|s| s.get("acts")) {
            for (rule, s) in by {
                let at = |k: &str| s.get(k).and_then(Json::as_int).unwrap_or(0).max(0);
                if at("count") > 0 {
                    sums.push((
                        rule.clone(),
                        Sum {
                            count: at("count"),
                            freed_bytes: at("freedBytes"),
                            freed_mb: at("freedMb"),
                            unknown_bytes: s
                                .get("unknownBytes")
                                .and_then(Json::as_int)
                                .map(|n| n.max(0)),
                        },
                    ));
                }
            }
        }
        let alert = |k: &str| {
            saved
                .as_ref()
                .and_then(|s| s.get(k))
                .filter(|v| matches!(v, Json::Num(_)))
                .cloned()
                .unwrap_or(Json::Null)
        };
        Cleaner {
            acts: Acts::new(dir),
            dir: dir.to_path_buf(),
            day_from,
            sums,
            alerts: [alert("alertedAt"), alert("memAlertedAt")],
            free: None,
            settle_ms: 1000,
            os: Box::new(RealOs),
            lowered: HashSet::new(),
            cap_held: HashMap::new(),
            relief: relief::State {
                respawning: read_list(&dir.join("respawning.json")),
                denied: read_list(&dir.join("denied.json")),
                ..relief::State::default()
            },
            refusal: None,
            unmatched_folders: Vec::new(),
            unmatched_procs: Vec::new(),
            watch: crate::removalcheck::Watch::open(dir, now),
        }
    }

    /// The second look at each removal and stop whose ten minutes are over, and the hourly `removals` line.
    pub fn second_look(&mut self, now: i64, processes: &mut dyn FnMut() -> Vec<Process>) {
        self.watch
            .look(now, processes, &crate::removalcheck::folder_back);
    }

    /// Holds the folders of a walk no rule matched, for the day line.
    pub fn note_unmatched_folders(&mut self, folders: Vec<String>) {
        self.unmatched_folders = folders;
    }

    /// Starts the list of processes no rule matched: a look gives the whole list each time.
    pub fn begin_unmatched_processes(&mut self) {
        self.unmatched_procs.clear();
    }

    /// Holds a process no rule matched, for the day line.
    pub fn note_unmatched_process(&mut self, p: &Process) {
        let mb = (p.footprint_kb as f64 / 1024.0).round() as i64;
        self.unmatched_procs
            .push((p.pid, crate::names::label_here(&p.command), mb));
    }

    /// What the process acts ask of the system (a test gives its own).
    pub fn with_os(mut self, os: Box<dyn Os>) -> Cleaner {
        self.os = os;
        self
    }

    /// Reads the free disk before and `settle_ms` after a removal of cloned or hard-linked files, to correct its bytes.
    pub fn with_free_disk(mut self, free: FreeDisk, settle_ms: u64) -> Cleaner {
        self.free = Some(free);
        self.settle_ms = settle_ms;
        self
    }

    pub fn with_acts(mut self, acts: Acts) -> Cleaner {
        self.acts = acts;
        self
    }

    /// The day's sums by rule, in the order the rules first cleared something.
    pub fn sums(&self) -> &[(String, Sum)] {
        &self.sums
    }

    /// Removes the folder at `path` judged as `judged` for `rule` (why: the judge's reason), when the removal of
    /// `act.rs` lets it go. `check` is the fresh check; `size` lists the folder's bytes when the check counted none.
    /// Gives the `act` line's object, or `None` when the lease or the setting refused (Node writes no line then).
    pub fn remove(
        &mut self,
        path: &str,
        judged: Option<&str>,
        rule: &str,
        why: &str,
        check: Recheck,
        size: &mut dyn FnMut(&Path) -> Option<u64>,
    ) -> Option<String> {
        self.remove_named(path, judged, rule, why, None, check, size)
    }

    /// As `remove`, with the agent and session the owner reader named, which the act line's maker carries.
    #[allow(clippy::too_many_arguments)]
    pub fn remove_named(
        &mut self,
        path: &str,
        judged: Option<&str>,
        rule: &str,
        why: &str,
        owner: Option<(&str, &str)>,
        check: Recheck,
        size: &mut dyn FnMut(&Path) -> Option<u64>,
    ) -> Option<String> {
        let target = Path::new(path);
        self.refusal = None;
        // The maker reads the folder's git config: before the folder goes, or the read finds nothing.
        let maker = crate::makers::maker_named(false, path, rule, owner, crate::makers::git_source);
        let shared = self.free.is_some() && (is_clone_folder(path) || holds_shared_files(target));
        let free_before = if shared {
            self.free.and_then(|f| f())
        } else {
            None
        };
        let mut sized = || match check()? {
            Check::Go { bytes: None } => Ok(Check::Go {
                bytes: size(target),
            }),
            other => Ok(other),
        };
        let result = self.acts.remove(target, judged, &mut sized).ok()?;
        let head = Obj::new()
            .str("act", "remove")
            .str("subject", "folder")
            .str("target", path)
            .str("rule", rule)
            .str("why", why)
            .raw("maker", &maker.render());
        let rec = match &result {
            Removal::Removed { bytes } => {
                crate::report::count_act();
                self.watch.add(false, path, rule, crate::log::now_ms());
                let mut o = head.raw("done", "true");
                let mut listed = None;
                let mut freed = *bytes;
                if let (Some(b), Some(before), Some(free)) = (*bytes, free_before, self.free) {
                    std::thread::sleep(std::time::Duration::from_millis(self.settle_ms));
                    if let Some(after) = free() {
                        listed = Some(b);
                        freed = Some(b.min(after.saturating_sub(before)));
                    }
                }
                o = match freed {
                    Some(b) => o.int("freedBytes", b as i64),
                    None => o.raw("freedBytes", "null"),
                };
                if let Some(l) = listed {
                    o = o.int("listedBytes", l as i64);
                }
                self.count(rule, freed.unwrap_or(0) as i64, 0, maker.app == UNKNOWN);
                o
            }
            Removal::Gone => head.raw("done", "false").raw("gone", "true"),
            Removal::Changed(m) => {
                let o = head.raw("done", "false").str("refused", m);
                if m.starts_with("it changed since") {
                    self.refusal = Some(Refusal::Changed);
                    o.raw("changed", "true")
                } else {
                    o
                }
            }
            Removal::Kept(m) | Removal::Failed(m) => {
                let lower = m.to_lowercase();
                if lower.contains("permission denied") || lower.contains("operation not permitted")
                {
                    self.refusal = Some(Refusal::Denied);
                }
                head.raw("done", "false").str("refused", m)
            }
        };
        Some(Obj::new().raw("act", &rec.build()).build())
    }

    /// Acts on the process `p` for the verdict the judge gave it: `end` for a remove (`lower`, `pause` or `resume` when
    /// the rule's act is one of those), `pause` for a pause, a keep does nothing. `rule` is the judge's; `now_ms` dates the CPU reading. Gives the `act` line's object, or `None`
    /// when nothing was done or the lease or the setting refused (Node writes no line then).
    pub fn act_process(
        &mut self,
        p: &Process,
        verdict: &Verdict,
        rule: &str,
        now_ms: i64,
    ) -> Option<String> {
        let (act, why) = match verdict {
            Verdict::Remove(w) => (gentle_act(rule).unwrap_or("end"), w),
            Verdict::Pause(w) => ("pause", w),
            Verdict::Keep(_) => return None,
        };
        // A process no rule matches is only named, never ended or held (`act: "name"` in `src/judge.mjs`): its parent
        // is launchd for every app the user opened and every service, so "its owner is gone" says nothing there.
        if rule == NO_RULE || rule_of_why(why) == NO_RULE {
            return None;
        }
        // The engine never ends itself, the other engine or the probe that engine started: the judge reads each of
        // them as a program no rule matches whose owner (launchd) is gone.
        if self.is_engine(p) {
            return None;
        }
        // The judged list gives no footprint or CPU time (it reads only the table); read them now, before the act
        // takes the process away, so `freedMb` and `freedCpuPct` hold what it used.
        let mut filled = p.clone();
        if p.footprint_kb == 0 && p.cpu_ms == 0 {
            if let Some((cpu_ms, footprint_kb)) = self.os.usage(p.pid) {
                filled.cpu_ms = cpu_ms;
                filled.footprint_kb = footprint_kb;
            }
        }
        let p = &filled;
        let target = Target {
            pid: p.pid,
            started_ms: p.started_ms,
            was: Vec::new(),
        };
        let maker = crate::makers::maker_of(true, &p.command, rule, crate::makers::git_source);
        // Lowering a process already lowered changes nothing: it is not done and written again each turn.
        let key = (p.pid, p.started_ms);
        if act == "lower" && self.lowered.contains(&key) {
            return None;
        }
        let (done, refused) = if act == "end" {
            match self.acts.end(&mut *self.os, &target).ok()? {
                Ended::Stopped | Ended::Forced => (true, None),
                Ended::No(m) => (false, Some(m)),
            }
        } else {
            let how = Hold::parse(act)?;
            match self.acts.hold(&mut *self.os, &target, how).ok()? {
                Held::Held => (true, None),
                Held::No(m) => (false, Some(m)),
            }
        };
        if done {
            crate::report::count_act();
            note_act(act, rule);
            if act == "end" {
                self.watch.add(true, &p.command, rule, crate::log::now_ms());
            }
            match act {
                "lower" => {
                    self.lowered.insert(key);
                }
                "resume" => {
                    self.lowered.remove(&key);
                }
                _ => {}
            }
        }
        let mut rec = Obj::new()
            .str("act", act)
            .str("subject", "process")
            .str(
                "target",
                &format!("{} ({})", p.pid, crate::names::label_here(&p.command)),
            )
            .str("rule", rule)
            .str("why", why)
            .raw("maker", &maker.render())
            .raw("done", if done { "true" } else { "false" })
            .opt_num("freedCpuPct", cpu_pct(p, now_ms));
        // The memory it held alone, read with the process list; null when it could not be read.
        let mb = (p.footprint_kb > 0).then(|| (p.footprint_kb as f64 / 1024.0).round() as i64);
        if done && act == "end" {
            rec = match mb {
                Some(m) => rec.int("freedMb", m),
                None => rec.raw("freedMb", "null"),
            };
        }
        if let Some(m) = &refused {
            rec = rec.str("refused", m);
        }
        if done {
            let freed = if act == "end" { mb.unwrap_or(0) } else { 0 };
            self.count(rule, 0, freed, false);
        }
        Some(Obj::new().raw("act", &rec.build()).build())
    }

    /// Asks each of `open` (the listed apps that are open) to quit, one summary line. Terminal stays: a quit could end
    /// a running command. `None` when nothing was open. The act runs only while this engine is the one that acts.
    pub fn quit_listed_apps(&mut self, open: &[String], cause: &str) -> Option<String> {
        if open.is_empty() {
            return None;
        }
        let (mut quit, mut kept, mut failed) = (Vec::new(), Vec::new(), Vec::new());
        for app in open {
            if crate::virama::KEPT_APPS.contains(&app.as_str()) {
                kept.push(app.clone());
                continue;
            }
            match self.acts.quit_app(&mut *self.os, app) {
                Ok(true) => quit.push(app.clone()),
                Ok(false) => failed.push(app.clone()),
                // Another engine acts now, or the setting names none: nothing is asked of any app.
                Err(_) => return None,
            }
        }
        if !quit.is_empty() {
            crate::virama::note(crate::virama::Action::QuitListedApps);
            crate::report::count_act();
        }
        let rec = Obj::new()
            .str("act", "quit-apps")
            .str("subject", "apps")
            .str("cause", cause)
            .str("result", if quit.is_empty() { "none quit" } else { "quit" })
            .strs("quit", &quit)
            .strs("kept", &kept)
            .strs("failed", &failed)
            .build();
        Some(Obj::new().raw("act", &rec).build())
    }

    /// The per-kind run cap, once for each check: the newest runs over a kind's cap are paused (every process of the
    /// run), and the oldest run the cap paused comes back when a place is free and the Mac is not hot. A hold whose
    /// run left is forgotten. One `act` line for each run paused or brought back.
    pub fn cap_check(
        &mut self,
        runs: &[crate::virama::CapRun],
        all: &[Process],
        hot: bool,
    ) -> Vec<String> {
        let live: HashSet<(i32, i64)> = all.iter().map(|p| (p.pid, p.started_ms)).collect();
        self.cap_held.retain(|root, _| live.contains(root));
        let held: HashSet<(i32, i64)> = self.cap_held.keys().copied().collect();
        let plan = crate::virama::plan_caps(runs, &held, hot);
        let mut lines = Vec::new();
        for key in plan.pause {
            let Some(run) = runs.iter().find(|r| r.key() == key) else {
                continue;
            };
            let mut stopped = Vec::new();
            for p in &run.procs {
                let t = Target {
                    pid: p.pid,
                    started_ms: p.started_ms,
                    was: Vec::new(),
                };
                match self.acts.hold(&mut *self.os, &t, Hold::Pause) {
                    Ok(Held::Held) => stopped.push(t),
                    Ok(Held::No(_)) => {}
                    Err(_) => return lines,
                }
            }
            if stopped.is_empty() {
                continue;
            }
            crate::virama::note(crate::virama::Action::RunCap);
            crate::report::count_act();
            lines.push(self.cap_line("cap-pause", run, stopped.len()));
            self.cap_held.insert(key, stopped);
        }
        for key in plan.resume {
            let (Some(run), Some(targets)) = (
                runs.iter().find(|r| r.key() == key),
                self.cap_held.get(&key).cloned(),
            ) else {
                continue;
            };
            let mut back = 0;
            for t in &targets {
                if matches!(
                    self.acts.hold(&mut *self.os, t, Hold::Resume),
                    Ok(Held::Held)
                ) {
                    back += 1;
                }
            }
            self.cap_held.remove(&key);
            crate::virama::note(crate::virama::Action::Resume);
            crate::report::count_act();
            lines.push(self.cap_line("cap-resume", run, back));
        }
        lines
    }

    fn cap_line(&self, act: &str, run: &crate::virama::CapRun, processes: usize) -> String {
        let rec = Obj::new()
            .str("act", act)
            .str("subject", "run")
            .str("kind", &run.kind)
            .int("cap", run.cap as i64)
            .str(
                "target",
                &format!(
                    "{} ({})",
                    run.root,
                    run.procs
                        .first()
                        .map(|p| crate::names::label_here(&p.command))
                        .unwrap_or_default()
                ),
            )
            .int("processes", processes as i64)
            .raw("done", "true")
            .build();
        Obj::new().raw("act", &rec).build()
    }

    /// True for this process, the Node engine named by its lock file and the probe that engine started.
    fn is_engine(&self, p: &Process) -> bool {
        let own = std::process::id() as i32;
        let node = std::fs::read_to_string(self.dir.join("engine.pid"))
            .ok()
            .and_then(|t| t.trim().parse::<i32>().ok());
        p.pid == own || p.ppid == own || node.is_some_and(|n| p.pid == n || p.ppid == n)
    }

    fn count(&mut self, rule: &str, bytes: i64, mb: i64, unknown: bool) {
        let more = if unknown { bytes } else { 0 };
        match self.sums.iter_mut().find(|(r, _)| r == rule) {
            Some((_, s)) => {
                s.count += 1;
                s.freed_bytes += bytes;
                s.freed_mb += mb;
                s.unknown_bytes = Some(s.unknown_bytes.unwrap_or(0) + more);
            }
            None => self.sums.push((
                rule.to_string(),
                Sum {
                    count: 1,
                    freed_bytes: bytes,
                    freed_mb: mb,
                    unknown_bytes: Some(more),
                },
            )),
        }
        self.save();
    }

    /// The day line when 24 hours have passed since the day began (`day` of `src/report.mjs`): the acts summed by rule
    /// and the share of the freed space whose app is unknown. The folders and processes no rule matched are not read
    /// by this engine yet, so they are listed empty. The next day starts now, with no sums.
    pub fn day_line(&mut self, now: i64) -> Option<String> {
        // Node's report counts and writes the day only while its engine cleans: so does this one.
        if now - self.day_from < DAY_MS
            || crate::engineswitch::read_engine(&self.dir) != crate::engineswitch::Engine::Rust
        {
            return None;
        }
        let freed: i64 = self.sums.iter().map(|(_, s)| s.freed_bytes).sum();
        let tracked = self.sums.iter().any(|(_, s)| s.unknown_bytes.is_some());
        let mut day = Obj::new()
            .str("from", &crate::log::iso(self.day_from))
            .str("to", &crate::log::iso(now))
            .raw("acts", &self.acts_json());
        if freed > 0 && tracked {
            let unknown: i64 = self.sums.iter().filter_map(|(_, s)| s.unknown_bytes).sum();
            let share = (unknown as f64 / freed as f64 * 1000.0).round() / 1000.0;
            day = day.opt_num("unknownShare", Some(share));
        }
        let day = day.raw("unmatched", &self.unmatched_json());
        self.day_from = now;
        self.sums.clear();
        self.save();
        Some(Obj::new().raw("day", &day.build()).build())
    }

    /// The biggest folders and processes no rule matched, as `unmatched` of the day line in `src/report.mjs`.
    fn unmatched_json(&self) -> String {
        let mut folders: Vec<(&String, u64)> = self
            .unmatched_folders
            .iter()
            .map(|p| (p, tree_bytes(Path::new(p)).unwrap_or(0)))
            .collect();
        folders.sort_by_key(|(_, b)| std::cmp::Reverse(*b));
        let folders: Vec<String> = folders
            .iter()
            .take(HOLDERS)
            .map(|(p, b)| Obj::new().str("path", p).int("bytes", *b as i64).build())
            .collect();
        let mut procs: Vec<&(i32, String, i64)> = self.unmatched_procs.iter().collect();
        procs.sort_by_key(|(_, _, mb)| std::cmp::Reverse(*mb));
        let procs: Vec<String> = procs
            .iter()
            .take(HOLDERS)
            .map(|(pid, name, mb)| {
                Obj::new()
                    .int("pid", *pid as i64)
                    .str("name", name)
                    .int("rssMb", *mb)
                    .build()
            })
            .collect();
        format!(
            "{{\"folders\":[{}],\"processes\":[{}]}}",
            folders.join(","),
            procs.join(",")
        )
    }

    /// Orders the folders the judge let go as `src/relief.mjs` does: the ones that came back or were refused for want of
    /// permission are only named (the second list), the rest go largest first. Gives the paths to act on, in order.
    pub fn relief_order(&self, goes: &[(String, u64)], now: i64) -> Vec<String> {
        let items: Vec<relief::Item> = goes
            .iter()
            .map(|(path, bytes)| relief::Item {
                key: path.clone(),
                folder: true,
                bytes: *bytes as i64,
                waste: true,
                act: "remove".to_string(),
            })
            .collect();
        relief::plan(&items, &self.relief, now, false).acts
    }

    /// Takes the last refusal into the relief lists: a refusal for want of permission is held a day (`denied.json`), a
    /// folder that changed for an hour.
    fn note_refusal(&mut self, path: &str, now: i64) {
        match self.refusal.take() {
            Some(Refusal::Denied) => {
                self.relief.denied.insert(path.to_string(), now);
                let mut list: Vec<(&String, &i64)> = self.relief.denied.iter().collect();
                list.sort();
                let text = format!(
                    "[{}]",
                    list.iter()
                        .map(|(k, at)| {
                            let mut q = String::new();
                            crate::log::json_string(k, &mut q);
                            format!("[{q},{at}]")
                        })
                        .collect::<Vec<_>>()
                        .join(",")
                );
                let _ = crate::replace::replace(&self.dir.join("denied.json"), |out| {
                    use std::io::Write;
                    out.write_all(text.as_bytes())
                });
            }
            Some(Refusal::Changed) => {
                self.relief.changing.insert(path.to_string(), now);
            }
            None => {}
        }
    }

    fn acts_json(&self) -> String {
        let mut acts = Obj::new();
        for (rule, s) in &self.sums {
            let mut one = Obj::new()
                .int("count", s.count)
                .int("freedBytes", s.freed_bytes)
                .int("freedMb", s.freed_mb);
            if let Some(u) = s.unknown_bytes {
                one = one.int("unknownBytes", u);
            }
            acts = acts.raw(rule, &one.build());
        }
        acts.build()
    }

    /// The day's state as `report.json` holds it. A save that fails is dropped: the next act writes it again.
    fn save(&self) {
        let acts = self.acts_json();
        let text = Obj::new()
            .int("dayFrom", self.day_from)
            .raw("acts", &acts)
            .raw("alertedAt", &self.alerts[0].render())
            .raw("memAlertedAt", &self.alerts[1].render())
            .build();
        let _ = crate::replace::replace(&self.dir.join(REPORT_FILE), |out| {
            use std::io::Write;
            out.write_all(text.as_bytes())?;
            out.write_all(b"\n")
        });
    }
}

/// The CPU a process used since it started, in percent of one core, to one decimal (the `cpu` of Node's process list);
/// `None` when its start or its CPU time is not known.
pub fn cpu_pct(p: &Process, now_ms: i64) -> Option<f64> {
    let alive = now_ms - p.started_ms;
    if p.started_ms <= 0 || alive <= 0 {
        return None;
    }
    Some((p.cpu_ms as f64 / alive as f64 * 1000.0).round() / 10.0)
}

/// The rule name the judge gives a process that no rule matches.
const NO_RULE: &str = "no-rule-process";

/// True for a process no rule matches (its verdict names no rule or the no-rule one).
pub fn is_no_rule(rule: &str, why: &str) -> bool {
    rule == NO_RULE || rule_of_why(why) == NO_RULE
}

/// The act of a rule that lowers, pauses or resumes instead of ending, from the rule's facts.
fn gentle_act(rule: &str) -> Option<&'static str> {
    let r = crate::rulejudge::rule(rule)?;
    ["lower", "pause", "resume"]
        .into_iter()
        .find(|a| r.act == *a)
}

/// Notes the Virama action an act of the loop stands for.
fn note_act(act: &str, rule: &str) {
    use crate::virama::{note, Action};
    match act {
        "end" => {
            note(Action::EndDeadWork);
            if let Some(a) = crate::virama::action_of_rule(rule) {
                note(a);
            }
        }
        "lower" => note(Action::Lower),
        "pause" => note(Action::Pause),
        "resume" => note(Action::Resume),
        _ => {}
    }
}

/// The rule a verdict's reason names (`rule <name>: ...`); `heat` when it names none.
pub fn rule_of_why(why: &str) -> &str {
    why.strip_prefix("rule ")
        .and_then(|r| r.split(':').next())
        .unwrap_or("heat")
}

/// Chrome's code-signing copies are cloned files: they share blocks with their original.
fn is_clone_folder(path: &str) -> bool {
    path.split('/').any(|n| n.ends_with(".code_sign_clone"))
}

/// A folder holds a file with a link count above 1, within the first 2000 entries (`holdsSharedFiles`).
fn holds_shared_files(path: &Path) -> bool {
    let mut left = 2000i32;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            left -= 1;
            if left < 0 {
                return false;
            }
            let Ok(m) = e.path().symlink_metadata() else {
                continue;
            };
            if m.is_dir() {
                stack.push(e.path());
            } else if m.nlink() > 1 {
                return true;
            }
        }
    }
    false
}

/// A judge with a `Cleaner`: it answers as the judge inside does, and lets the loop remove the folders it let go.
pub struct CleaningJudge<J: Judge> {
    pub inner: J,
    pub cleaner: std::rc::Rc<RefCell<Cleaner>>,
    /// Lists a folder's bytes when the check counted none (a test gives its own).
    pub size: fn(&Path) -> Option<u64>,
}

impl<J: Judge> CleaningJudge<J> {
    pub fn new(inner: J, cleaner: Cleaner) -> Self {
        Self::shared(inner, std::rc::Rc::new(RefCell::new(cleaner)))
    }

    /// With a cleaner the process job holds too, so the day's sums in `report.json` have one writer.
    pub fn shared(inner: J, cleaner: std::rc::Rc<RefCell<Cleaner>>) -> Self {
        CleaningJudge {
            inner,
            cleaner,
            size: tree_bytes,
        }
    }
}

impl<J: Judge> Judge for CleaningJudge<J> {
    fn begin(&mut self) {
        self.inner.begin();
    }
    fn end(&mut self) {
        self.inner.end();
    }
    fn ask(&mut self, path: &str) -> Verdict {
        self.inner.ask(path)
    }
    fn ask_asked(&mut self, path: &str) -> (Verdict, u8) {
        self.inner.ask_asked(path)
    }
    fn look_print(&mut self) -> Option<String> {
        self.inner.look_print()
    }
    fn low_space(&self) -> bool {
        self.inner.low_space()
    }
    fn ask_rule(&mut self, path: &str, rule: Option<&str>) -> (Verdict, u8) {
        self.inner.ask_rule(path, rule)
    }
    fn recheck_rule(&mut self, path: &str, rule: Option<&str>) -> (Verdict, u8) {
        self.inner.recheck_rule(path, rule)
    }
    fn print(&mut self, path: &str) -> Option<String> {
        self.inner.print(path)
    }
    fn note_events(&mut self, dirty: &crate::events::Dirty) {
        self.inner.note_events(dirty);
    }
    fn note_plain(&mut self, plain: std::rc::Rc<crate::plainset::PlainSet>) {
        self.inner.note_plain(plain);
    }
    fn day_line(&mut self, now: i64) -> Option<String> {
        self.cleaner.borrow_mut().day_line(now)
    }
    fn owner_of(&mut self, path: &str) -> Option<(String, String)> {
        self.inner.owner_of(path)
    }
    fn note_unmatched(&mut self, folders: Vec<String>) {
        self.cleaner.borrow_mut().note_unmatched_folders(folders);
    }
    fn find_extra(&mut self) -> Vec<(String, &'static str)> {
        self.inner.find_extra()
    }
    fn act_removes(&mut self, goes: Vec<crate::run::Go>, now: i64) -> Vec<String> {
        let mut lines = Vec::new();
        self.act_removes_checked(goes, now, &mut |_, _| None, &mut |l| lines.push(l));
        lines
    }
    fn act_removes_checked(
        &mut self,
        goes: Vec<crate::run::Go>,
        now: i64,
        may: &mut crate::run::MayRemove,
        emit: &mut dyn FnMut(String),
    ) {
        // Listed before any check: a large folder takes long to list, and the check must be the last thing before
        // the removal.
        let listed: HashMap<&str, Option<u64>> = goes
            .iter()
            .map(|g| (g.path.as_str(), (self.size)(Path::new(&g.path))))
            .collect();
        let sized: Vec<(String, u64)> = goes
            .iter()
            .map(|g| (g.path.clone(), listed[g.path.as_str()].unwrap_or(0)))
            .collect();
        let order = self.cleaner.borrow().relief_order(&sized, now);
        for path in order {
            let Some(g) = goes.iter().find(|g| g.path == path) else {
                continue;
            };
            let inner = RefCell::new(&mut self.inner);
            let rule = g.rule.as_deref();
            let bytes = listed[g.path.as_str()];
            // `may` comes last: its read of the tree is the nearest to the delete, and `Acts` compares the folder's
            // identity and times after it.
            let mut check = || match inner.borrow_mut().recheck_rule(&g.path, rule).0 {
                Verdict::Remove(_) => Ok(match may(&g.path, rule) {
                    Some(why) => Check::Keep(why.to_string()),
                    None => Check::Go { bytes },
                }),
                Verdict::Keep(w) | Verdict::Pause(w) => Ok(Check::Keep(w)),
            };
            let owner = g.owner.as_ref().map(|(a, s)| (a.as_str(), s.as_str()));
            let mut cleaner = self.cleaner.borrow_mut();
            if let Some(line) = cleaner.remove_named(
                &g.path,
                g.judged.as_deref(),
                rule.unwrap_or("heat"),
                &g.why,
                owner,
                &mut check,
                &mut self.size,
            ) {
                emit(line);
            }
            cleaner.note_refusal(&g.path, now);
        }
    }
    fn act_remove(
        &mut self,
        path: &str,
        rule: Option<&str>,
        why: &str,
        judged: Option<&str>,
    ) -> Option<String> {
        // The fresh check asks the judge again: a keep now keeps the folder.
        let inner = RefCell::new(&mut self.inner);
        let mut check = || match inner.borrow_mut().recheck_rule(path, rule).0 {
            Verdict::Remove(_) => Ok(Check::Go { bytes: None }),
            Verdict::Keep(w) | Verdict::Pause(w) => Ok(Check::Keep(w)),
        };
        self.cleaner.borrow_mut().remove(
            path,
            judged,
            rule.unwrap_or("heat"),
            why,
            &mut check,
            &mut self.size,
        )
    }
}
