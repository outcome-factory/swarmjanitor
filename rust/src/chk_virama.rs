//! The `virama-parity` check: every action Virama took (`virama.rs`, eleven of them) is planted once and driven through
//! the loop's own calls with a made-up system, and one line is added to `results.jsonl`:
//! `{"at","check":"virama-parity","ok","actions","missing"}`. An action the loop never reaches is named in `missing` and
//! makes `ok` false, so an action with no caller in the running loop fails the check.
//!
//! The made-up system ends, stops, lowers and quits nothing real: every act goes through a recording `Os`. The drill
//! runs in the `checks` program, a process of its own, and touches only a temporary folder.

use crate::act::Os;
use crate::clean::Cleaner;
use crate::fullpass::append_line;
use crate::log::{iso, json_string, Log};
use crate::lookloop::{LookSource, Readers};
use crate::readings::{Pressure, Source};
use crate::run::{run_jobs, LookJob, ProcessJob, SpellJob, WatchJob};
use crate::sys::{Priority, Sent};
use crate::types::{GitAnswer, OwnerAnswer, Process, Verdict};
use crate::virama::{self, ACTIONS};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

const NOW: i64 = 3_600_000;
const BULK_RULES: &str = r#"{
  "lower-bulk-work":{"marks":{"bulk":"^planted-bulk-"}},
  "pause-bulk-work":{"marks":{"bulk":"^planted-bulk-","pauseForeground":true}},
  "resume-bulk-work":{"marks":{"bulk":"^planted-bulk-"}}
}"#;

type Shared = Rc<RefCell<Vec<Process>>>;

/// A system that keeps a process list: a stop marks a process stopped, a continue clears it, an end removes it.
struct Rec {
    list: Shared,
    quit: Rc<RefCell<Vec<String>>>,
}

impl Os for Rec {
    fn processes(&mut self) -> Option<Vec<Process>> {
        Some(self.list.borrow().clone())
    }
    fn signal(&mut self, pid: i32, sig: i32) -> Sent {
        let mut l = self.list.borrow_mut();
        match sig {
            15 | 9 => l.retain(|p| p.pid != pid),
            17 => l
                .iter_mut()
                .filter(|p| p.pid == pid)
                .for_each(|p| p.stopped = true),
            19 => l
                .iter_mut()
                .filter(|p| p.pid == pid)
                .for_each(|p| p.stopped = false),
            _ => {}
        }
        Sent::Sent
    }
    fn priority(&mut self, _pid: i32, _how: Priority) -> Sent {
        Sent::Sent
    }
    fn alive(&mut self, pid: i32) -> bool {
        self.list.borrow().iter().any(|p| p.pid == pid)
    }
    fn sleep(&mut self, _ms: u64) {}
    fn usage(&mut self, _pid: i32) -> Option<(u64, u64)> {
        Some((0, 0))
    }
    fn quit_app(&mut self, name: &str) -> bool {
        self.quit.borrow_mut().push(name.to_string());
        true
    }
}

fn planted(pid: i32, ppid: i32, command: &str) -> Process {
    Process {
        pid,
        ppid,
        uid: 501,
        started_ms: 1_000 + pid as i64,
        command: command.to_string(),
        ..Process::default()
    }
}

fn fresh_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sj-virama-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::create_dir_all(&d);
    d
}

fn no_jobs(_: &[Process]) -> Option<HashSet<i32>> {
    Some(HashSet::new())
}
fn no_listeners(_: &[Process]) -> HashSet<i32> {
    HashSet::new()
}
fn no_cwd(_: i32) -> Option<String> {
    None
}
fn tool_files(_: &[Process]) -> HashMap<i32, Vec<crate::shapes::OpenFile>> {
    let used = crate::shapes::OpenFile {
        kind: "IPv4".into(),
        dev: "0x1".into(),
        name: "127.0.0.1:1->127.0.0.1:2".into(),
    };
    [(11, vec![used]), (12, Vec::new())].into()
}

fn readers() -> Readers {
    Readers {
        launchd: no_jobs,
        listening: no_listeners,
        cwd: no_cwd,
        ..Readers::default()
    }
}

fn source(dir: &Path, r: Readers) -> LookSource {
    let facts = dir.join("facts.json");
    let _ = std::fs::write(&facts, crate::lookconf::FACTS);
    LookSource::new(Some(facts), 501)
        .with_home(Some("/Users/test".into()))
        .with_clock(NOW, vec!["/tmp".into()])
        .with_readers(r)
        .with_never_touch_set(false)
}

/// The judge and the act as the loop calls them for one process list: what `run.rs` does in a look.
fn judge_and_act(src: &LookSource, cleaner: &mut Cleaner, all: &[Process]) {
    src.judge_processes_with(
        &[],
        all.to_vec(),
        &mut |_| OwnerAnswer::Over { who: "gone".into() },
        &mut |p, v| {
            let why = match v {
                Verdict::Remove(w) | Verdict::Pause(w) | Verdict::Keep(w) => w,
            };
            let _ = cleaner.act_process(p, v, crate::clean::rule_of_why(why), NOW);
        },
    );
}

fn cleaner(dir: &Path, list: &[Process]) -> (Cleaner, Shared, Rc<RefCell<Vec<String>>>) {
    let shared: Shared = Rc::new(RefCell::new(list.to_vec()));
    let quit = Rc::new(RefCell::new(Vec::new()));
    let os = Rec {
        list: shared.clone(),
        quit: quit.clone(),
    };
    (Cleaner::new(dir, NOW).with_os(Box::new(os)), shared, quit)
}

/// The process rules that end: leftover test runs and an orphan command (the end of dead work), an idle tool server
/// copy, and a runaway command.
fn end_rules(dir: &Path) {
    let _ = std::fs::write(dir.join("settings.json"), "{\"engine\":\"rust\"}\n");
    let leftover = [planted(100, 1, "node --test planted-finished.test.mjs")];
    let (mut c, _, _) = cleaner(dir, &leftover);
    judge_and_act(&source(dir, readers()), &mut c, &leftover);

    let cmd = "node /opt/tools/files-server";
    let sized = |pid: i32, ppid: i32, mb: u64, command: &str| Process {
        footprint_kb: mb * 1024,
        ..planted(pid, ppid, command)
    };
    let tools = [
        sized(5, 1, 10, "/opt/tools/codex"),
        sized(11, 5, 10, cmd),
        sized(12, 5, 10, cmd),
    ];
    let (mut c, _, _) = cleaner(dir, &tools);
    let mut src = source(
        dir,
        Readers {
            open_files: tool_files,
            ..readers()
        },
    );
    src.set_heat(true, false);
    judge_and_act(&src, &mut c, &tools);

    let checkout = dir.join("unsaved-checkout");
    let _ = std::fs::create_dir_all(checkout.join(".git"));
    let big = [
        sized(200, 1, 50, "/opt/tools/codex"),
        sized(210, 200, 1, "/bin/zsh -c run"),
        sized(211, 210, 550, "node /srv/leak.mjs"),
    ];
    let (mut c, _, _) = cleaner(dir, &big);
    let mut src = source(
        dir,
        Readers {
            total_mb: || Some(1000.0),
            cwd: |_| Some("/sj-no-checkout".into()),
            git: |_| GitAnswer::Clean,
            ..readers()
        },
    );
    src.set_heat(true, false);
    src.set_critical_since(Some(NOW - 30_000));
    judge_and_act(&src, &mut c, &big);
}

/// Everything the watch and the look do in the loop: the hot and the cool spell, the bulk rules, the listed apps and
/// the run cap, each planted once, and the loop run for a few turns.
struct Hot {
    turn: u64,
}

impl Source for Hot {
    fn now_ms(&mut self) -> i64 {
        self.turn += 1;
        self.turn as i64 * 1000
    }
    fn pressure(&mut self) -> Option<Pressure> {
        // Hot for the first five readings (the loop reads once each turn), then cool.
        Some(if self.turn <= 5 {
            Pressure::Warn
        } else {
            Pressure::Normal
        })
    }
    fn cpu_pct(&mut self) -> Option<f64> {
        Some(1.0)
    }
    fn processes(&mut self) -> Vec<Process> {
        Vec::new()
    }
}

fn loop_cases(dir: &Path) {
    let _ = std::fs::write(
        dir.join("settings.json"),
        "{\"engine\":\"rust\",\"quitApps\":[\"Planted Viewer\"],\"kindCaps\":{\"^planted-capped-\":1}}\n",
    );
    let _ = std::fs::write(dir.join("rules.json"), BULK_RULES);
    let list = [
        planted(300, 1, "planted-bulk-run"),
        planted(310, 1, "planted-capped-a"),
        planted(311, 1, "planted-capped-b"),
        planted(
            320,
            1,
            "/Applications/Planted Viewer.app/Contents/MacOS/Planted Viewer",
        ),
    ];
    let (c, shared, _) = cleaner(dir, &list);
    let cleaner = Rc::new(RefCell::new(c));
    let src = source(dir, readers()).with_settings(dir, Vec::new());
    let mut read = {
        let s = shared.clone();
        move || s.borrow().clone()
    };
    let mut all = {
        let s = shared.clone();
        move || s.borrow().clone()
    };
    let job = ProcessJob {
        every_turns: 1,
        read: &mut read,
        look: Some(LookJob {
            source: src,
            all: &mut all,
            owners: None,
            cleaner: Some(cleaner),
        }),
    };
    let mut cool_level = {
        let mut n = 0;
        move || {
            n += 1;
            Some(if n <= 3 { 2 } else { 1 })
        }
    };
    let mut watch_source = Hot { turn: 0 };
    let mut sink: Vec<u8> = Vec::new();
    let mut log = Log::new(&mut sink);
    run_jobs(
        &mut log,
        Some(9),
        Duration::ZERO,
        None,
        Some(job),
        Some(SpellJob {
            dir: dir.to_path_buf(),
            level: &mut cool_level,
        }),
        Some(&dir.join("rust-report.json")),
        Some(WatchJob {
            source: &mut watch_source,
            guards: None,
        }),
    );
}

/// Plants each action and runs the loop; the names of the actions it never did. Uses the notes of `virama.rs`, which
/// are process-wide, so two drills must not run at once in one process.
pub fn drill() -> Vec<&'static str> {
    virama::reset();
    let dir = fresh_dir("drill");
    end_rules(&dir);
    let loop_dir = fresh_dir("loop");
    loop_cases(&loop_dir);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&loop_dir);
    virama::missing()
}

/// The line of one reading.
pub fn reading_line(at_ms: i64, missing: &[&str]) -> String {
    let names: Vec<String> = missing
        .iter()
        .map(|n| {
            let mut s = String::new();
            json_string(n, &mut s);
            s
        })
        .collect();
    format!(
        "{{\"at\":\"{}\",\"check\":\"virama-parity\",\"ok\":{},\"actions\":{},\"missing\":[{}]}}\n",
        iso(at_ms),
        missing.is_empty(),
        ACTIONS.len(),
        names.join(",")
    )
}

/// Runs the drill and adds its line to `results.jsonl` in `dir`; gives the line.
pub fn run(dir: &Path, now: i64, _args: &[String]) -> Vec<String> {
    let line = reading_line(now, &drill());
    append_line(dir, &line);
    vec![line]
}
