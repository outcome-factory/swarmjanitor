//! The loop ends or holds the processes its judge picks, through the acts of `act.rs`, and writes what the Node engine
//! writes: one `act` line for each (`freedCpuPct` on each `end` and `pause`) and the day's sums in `report.json`. The
//! same planted processes are acted on by `test/process-act-parity.test.mjs` with the Node engine, and both must give
//! `fixtures/process-act-expected.json`.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use swarmjanitor::act::Os;
use swarmjanitor::clean::Cleaner;
use swarmjanitor::json::{self, Json};
use swarmjanitor::log::Log;
use swarmjanitor::lookloop::LookSource;
use swarmjanitor::owners::set::OwnerPaths;
use swarmjanitor::run::{run_jobs, LookJob, ProcessJob};
use swarmjanitor::sys::{Priority, Sent};
use swarmjanitor::types::{OwnerAnswer, Process, Verdict};

const NOW: i64 = 1_000_000;

fn proc(pid: i32, ppid: i32, command: &str, started_ms: i64, cpu_ms: u64, kb: u64) -> Process {
    Process {
        pid,
        ppid,
        uid: 501,
        started_ms,
        footprint_kb: kb,
        cpu_ms,
        stopped: false,
        command: command.to_string(),
    }
}

/// The planted processes: `a` is ended (5 percent of a core, 200 MB), `b` is paused (12.5 percent), `c` is gone
/// before the act reaches it.
fn planted() -> [Process; 3] {
    [
        proc(100, 1, "/opt/tools/helper-a", 970_000, 1_500, 204_800),
        proc(101, 1, "/opt/tools/helper-b", 900_000, 12_500, 51_200),
        proc(102, 1, "/opt/tools/helper-c", 900_000, 1_000, 10_240),
    ]
}

type Sent_ = Rc<RefCell<Vec<(i32, i32)>>>;

/// A system with a process list: a stop signal takes the process out of it, as the real one does.
struct Fake {
    list: Rc<RefCell<Vec<Process>>>,
    signals: Sent_,
}

impl Os for Fake {
    fn processes(&mut self) -> Option<Vec<Process>> {
        Some(self.list.borrow().clone())
    }
    fn signal(&mut self, pid: i32, sig: i32) -> Sent {
        self.signals.borrow_mut().push((pid, sig));
        if sig == 15 || sig == 9 {
            self.list.borrow_mut().retain(|p| p.pid != pid);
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
    fn usage(&mut self, pid: i32) -> Option<(u64, u64)> {
        self.list
            .borrow()
            .iter()
            .find(|p| p.pid == pid)
            .map(|p| (p.cpu_ms, p.footprint_kb))
    }
}

fn state(tag: &str, engine: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sj-pact-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("settings.json"),
        format!("{{\"engine\":\"{engine}\"}}\n"),
    )
    .unwrap();
    dir
}

fn cleaner(dir: &Path, listed: &[Process]) -> (Cleaner, Sent_) {
    let signals: Sent_ = Rc::default();
    let os = Fake {
        list: Rc::new(RefCell::new(listed.to_vec())),
        signals: signals.clone(),
    };
    (Cleaner::new(dir, NOW).with_os(Box::new(os)), signals)
}

fn normal(line: &str) -> Json {
    let Some(Json::Obj(members)) = json::parse(line) else {
        panic!("not an object: {line}");
    };
    members.into_iter().find(|(k, _)| k == "act").unwrap().1
}

fn fixture() -> Json {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/process-act-expected.json");
    json::parse(&fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn the_acts_end_and_hold_the_planted_processes_and_keep_node_s_lines_and_sums() {
    let dir = state("parity", "rust");
    let [a, b, c] = planted();
    // `c` left the list before the act reached it.
    let (mut cleaner, signals) = cleaner(&dir, &[a.clone(), b.clone()]);
    let lines: Vec<Json> = [
        cleaner.act_process(&a, &Verdict::Remove("finished".into()), "heat", NOW),
        cleaner.act_process(&b, &Verdict::Pause("hot".into()), "heat", NOW),
        cleaner.act_process(&c, &Verdict::Remove("finished".into()), "heat", NOW),
    ]
    .into_iter()
    .map(|l| normal(&l.unwrap()))
    .collect();
    let want = fixture();
    assert_eq!(Json::Arr(lines), *want.get("acts").unwrap());
    let report = json::parse(&fs::read_to_string(dir.join("report.json")).unwrap()).unwrap();
    assert_eq!(report.get("acts").unwrap(), want.get("day").unwrap());
    // A stop to `a`, a pause (SIGSTOP) to `b`, and nothing to `c`.
    assert_eq!(*signals.borrow(), vec![(100, 15), (101, 17)]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_keep_verdict_acts_on_nothing() {
    let dir = state("keep", "rust");
    let [a, ..] = planted();
    let (mut cleaner, signals) = cleaner(&dir, std::slice::from_ref(&a));
    assert!(cleaner
        .act_process(&a, &Verdict::Keep("its owner is alive".into()), "heat", NOW)
        .is_none());
    assert!(signals.borrow().is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn with_the_setting_at_node_no_process_is_signalled_and_nothing_is_logged() {
    let dir = state("node", "node");
    let [a, ..] = planted();
    let (mut cleaner, signals) = cleaner(&dir, std::slice::from_ref(&a));
    assert!(cleaner
        .act_process(&a, &Verdict::Remove("finished".into()), "heat", NOW)
        .is_none());
    assert!(signals.borrow().is_empty());
    assert!(!dir.join("report.json").exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_engine_never_ends_itself_the_node_engine_or_the_probe() {
    let dir = state("self", "rust");
    fs::write(dir.join("engine.pid"), "4242\n").unwrap();
    let own = std::process::id() as i32;
    let me = proc(own, 1, "/opt/tools/swarmjanitor-rs", 900_000, 1_000, 10_240);
    let node = proc(4242, 1, "/opt/tools/node engine", 900_000, 1_000, 10_240);
    let probe = proc(4243, 4242, "/opt/tools/probe", 900_000, 1_000, 10_240);
    let [a, ..] = planted();
    let (mut cleaner, signals) =
        cleaner(&dir, &[me.clone(), node.clone(), probe.clone(), a.clone()]);
    for p in [&me, &node, &probe] {
        assert!(cleaner
            .act_process(p, &Verdict::Remove("finished".into()), "heat", NOW)
            .is_none());
    }
    assert!(signals.borrow().is_empty());
    assert!(cleaner
        .act_process(&a, &Verdict::Remove("finished".into()), "heat", NOW)
        .is_some());
    assert_eq!(*signals.borrow(), vec![(100, 15)]);
    let _ = fs::remove_dir_all(&dir);
}

/// What the judge needs to give a verdict for a process: the protected list (empty) and the home folder.
fn source(dir: &Path) -> LookSource {
    fs::write(dir.join("facts.json"), "{\"protected\":[]}").unwrap();
    LookSource::new(Some(dir.join("facts.json")), 501).with_home(Some("/planted-home".into()))
}

#[test]
fn a_process_no_rule_matches_is_never_ended_even_when_its_owner_is_over() {
    let dir = state("owner", "rust");
    let [a, b, _] = planted();
    let (mut cleaner, signals) = cleaner(&dir, &[a.clone(), b.clone()]);
    let src = source(&dir);
    let mut lines = Vec::new();
    let judged = src.judge_processes_with(
        &[a.clone(), b.clone()],
        vec![a.clone(), b.clone()],
        // `a` has a live session; the session of `b` is over.
        &mut |p| {
            if p.pid == 100 {
                OwnerAnswer::Mine {
                    who: "a session".into(),
                }
            } else {
                OwnerAnswer::Over {
                    who: "a session".into(),
                }
            }
        },
        &mut |p, v| lines.extend(cleaner.act_process(p, v, "heat", NOW)),
    );
    assert_eq!((judged.asked, judged.kept), (2, 1));
    assert!(lines.is_empty(), "{lines:?}");
    assert!(signals.borrow().is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_loop_never_ends_an_app_or_service_that_no_rule_matches() {
    let dir = state("loop", "rust");
    // `kept` runs under `parent` (alive); the parent of `app` is gone: the judge says remove.
    let parent = proc(50, 1, "/opt/tools/parent", 100_000, 0, 0);
    let kept = proc(100, 50, "/opt/tools/helper-a", 970_000, 1_500, 204_800);
    let app = proc(101, 99, "/opt/tools/helper-b", 900_000, 12_500, 51_200);
    let all = vec![parent, kept.clone(), app.clone()];
    let (mut cleaner, signals) = cleaner(&dir, &all);
    let mut read = || vec![kept.clone(), app.clone()];
    let mut everything = || all.clone();
    let job = ProcessJob {
        every_turns: 1,
        read: &mut read,
        look: Some(LookJob {
            source: source(&dir),
            all: &mut everything,
            owners: Some(OwnerPaths::default()),
            cleaner: Some(&mut cleaner),
        }),
    };
    let mut log = Log::new(Vec::new());
    run_jobs(
        &mut log,
        Some(1),
        Duration::ZERO,
        None,
        Some(job),
        None,
        None,
        None,
    );
    let text = String::from_utf8(log.into_inner()).unwrap();
    let acts: Vec<&str> = text.lines().filter(|l| l.contains("\"act\":{")).collect();
    assert!(acts.is_empty(), "{text}");
    // The judge still answers for each: the app is counted, only the act is left out.
    assert!(
        text.contains("\"asked\":2") && text.contains("\"kept\":1"),
        "{text}"
    );
    assert!(signals.borrow().is_empty());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_process_judged_with_no_footprint_read_gives_its_memory_to_the_end_line() {
    let dir = state("usage", "rust");
    let [a, ..] = planted();
    let bare = proc(a.pid, a.ppid, "/opt/tools/helper-a", a.started_ms, 0, 0);
    let (mut cleaner, _) = cleaner(&dir, std::slice::from_ref(&a));
    let line = cleaner
        .act_process(&bare, &Verdict::Remove("finished".into()), "heat", NOW)
        .unwrap();
    let act = normal(&line);
    assert_eq!(act.get("freedMb").cloned(), Some(Json::Num(200.0)));
    assert_eq!(act.get("freedCpuPct").cloned(), Some(Json::Num(5.0)));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_process_judged_with_no_footprint_read_gives_its_memory_to_the_end_line() {
    let dir = state("usage", "rust");
    let [a, ..] = planted();
    let bare = proc(a.pid, a.ppid, "/opt/tools/helper-a", a.started_ms, 0, 0);
    let (mut cleaner, _) = cleaner(&dir, std::slice::from_ref(&a));
    let line = cleaner
        .act_process(&bare, &Verdict::Remove("finished".into()), "heat", NOW)
        .unwrap();
    let act = normal(&line);
    assert_eq!(act.get("freedMb").cloned(), Some(Json::Num(200.0)));
    assert_eq!(act.get("freedCpuPct").cloned(), Some(Json::Num(5.0)));
    let _ = fs::remove_dir_all(&dir);
}
