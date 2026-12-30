//! The loop's process question asks the process rules of `src/facts.json`: an open app, a launchd service and a
//! database that no rule names are never signalled, and one finished leftover for each rule the loop can read is ended.

use swarmjanitor::clean::rule_of_why;
use swarmjanitor::lookloop::{LookSource, Readers, TcpStates};
use swarmjanitor::owners::board::Board;
use swarmjanitor::owners::SessionMarks;
use swarmjanitor::types::{OwnerAnswer, Process, Verdict};

/// The real readers, except that no pid of this machine counts as a launchd job (the planted pids may be real ones).
fn test_readers() -> Readers {
    Readers {
        launchd: |_| Some(Default::default()),
        ..Readers::default()
    }
}

const NOW: i64 = 3_600_000;

fn orphan(pid: i32, command: &str) -> Process {
    Process {
        pid,
        ppid: 1,
        uid: 501,
        started_ms: 0,
        command: command.to_string(),
        ..Process::default()
    }
}

fn source(dir: &std::path::Path) -> LookSource {
    let facts = dir.join("facts.json");
    std::fs::write(&facts, include_str!("../../src/facts.json")).unwrap();
    LookSource::new(Some(facts), 501)
        .with_home(Some("/Users/test".into()))
        .with_clock(NOW, vec!["/tmp".into()])
        .with_readers(test_readers())
}

/// What the loop would act on: every verdict that is not a keep, with the rule it names.
fn acted(all: Vec<Process>, candidates: &[Process]) -> Vec<(i32, String)> {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("sj-loop-rules-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = source(&dir);
    let mut got = Vec::new();
    src.judge_processes_with(
        candidates,
        all,
        &mut |_| OwnerAnswer::Over { who: "gone".into() },
        &mut |p, v| {
            let why = match v {
                Verdict::Remove(w) | Verdict::Pause(w) | Verdict::Keep(w) => w,
            };
            got.push((p.pid, rule_of_why(why).to_string()));
        },
    );
    let _ = std::fs::remove_dir_all(&dir);
    got
}

#[test]
fn an_open_app_a_launchd_service_and_a_database_with_no_rule_are_never_signalled() {
    let list = vec![
        orphan(10, "/Applications/Notes.app/Contents/MacOS/Notes"),
        orphan(11, "/usr/libexec/examplesvcd --launchd"),
        orphan(
            12,
            "/opt/homebrew/bin/postgres -D /opt/homebrew/var/postgres",
        ),
    ];
    // Every act the loop would take names the rule no rule matches, which the act refuses; no real rule names one.
    for (pid, rule) in acted(list.clone(), &list) {
        assert_eq!(rule, "no-rule-process", "pid {pid} was named by a rule");
    }
}

#[test]
fn a_finished_leftover_of_each_readable_process_rule_is_ended() {
    let cases = [
        ("orphan-test-run", "node --test planted-finished.test.mjs"),
        ("unconnected-tool-server", "npx -y @planted/files-server"),
        (
            "gone-session-leftover",
            "/bin/zsh -c source /tmp/planted/.claude/shell-snapshots/snapshot-zsh-1.sh && eval 'npm run watch'",
        ),
        (
            "orphan-headless-browser",
            "/tmp/planted-browser/Chromium.app/Contents/MacOS/chrome-headless-shell --headless=new --user-data-dir=/tmp/planted-browser/profile",
        ),
    ];
    for (i, (rule, cmd)) in cases.iter().enumerate() {
        let p = orphan(100 + i as i32, cmd);
        let mut list = vec![orphan(10, "/Applications/Notes.app/Contents/MacOS/Notes")];
        list.push(p.clone());
        let got = acted(list, std::slice::from_ref(&p));
        assert!(
            got.contains(&(p.pid, rule.to_string())),
            "{rule}: the leftover is ended by its rule: {got:?}"
        );
        assert!(
            got.iter().all(|(pid, _)| *pid != 10),
            "{rule}: the app stays"
        );
    }
}

#[test]
fn a_process_a_rule_finds_but_the_loop_did_not_list_as_a_candidate_is_judged_too() {
    // The candidate list is the orphans; a rule's find reads the whole list.
    let p = orphan(200, "node --test planted-finished.test.mjs");
    let got = acted(vec![p.clone()], &[]);
    assert_eq!(got, vec![(200, "orphan-test-run".to_string())]);
}

// ── The rules that read more than the list: boards, ports, quiet time, headless jobs, session marks, heat ──────────

const MIN: i64 = 60_000;

fn dir_for(name: &str) -> std::path::PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("sj-loop-{name}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn source_in(dir: &std::path::Path, home: &str) -> LookSource {
    let facts = dir.join("facts.json");
    std::fs::write(&facts, include_str!("../../src/facts.json")).unwrap();
    LookSource::new(Some(facts), 501)
        .with_home(Some(home.into()))
        .with_clock(NOW, vec!["/tmp".into()])
        .with_readers(test_readers())
}

fn run_once(src: &LookSource, all: &[Process]) -> Vec<(i32, String)> {
    let mut got = Vec::new();
    src.judge_processes_with(
        &[],
        all.to_vec(),
        &mut |_| OwnerAnswer::Unknown,
        &mut |p, v| {
            let why = match v {
                Verdict::Remove(w) | Verdict::Pause(w) | Verdict::Keep(w) => w,
            };
            got.push((p.pid, rule_of_why(why).to_string()));
        },
    );
    got
}

fn board(state: &str) -> Board {
    Board {
        worktrees: "/work/wt".into(),
        work: None,
        runs: vec![("T-1-9".into(), state.into())],
        tickets: Vec::new(),
    }
}

#[test]
fn a_job_app_of_a_finished_board_run_is_ended_and_one_of_a_live_run_stays() {
    let dir = dir_for("jobapp");
    let app = orphan(300, "/work/wt/T-1-9/build/server");
    let done = source_in(&dir, "/Users/test").with_boards(vec![board("done")]);
    assert_eq!(
        run_once(&done, std::slice::from_ref(&app)),
        vec![(300, "gone-job-app".to_string())]
    );
    let live = source_in(&dir, "/Users/test").with_boards(vec![board("running")]);
    assert!(run_once(&live, std::slice::from_ref(&app)).is_empty());
    let none = source_in(&dir, "/Users/test");
    assert!(run_once(&none, &[app]).is_empty(), "no board is set");
    let _ = std::fs::remove_dir_all(&dir);
}

fn server_ports(_: &[Process]) -> TcpStates {
    [(400, (true, false)), (401, (true, true))].into()
}

fn lone_servers(p: &[Process]) -> TcpStates {
    p.iter().map(|q| (q.pid, (false, false))).collect()
}

fn readers(tcp: fn(&[Process]) -> TcpStates) -> Readers {
    Readers {
        tcp,
        ..test_readers()
    }
}

#[test]
fn a_dev_server_quiet_for_its_idle_time_is_ended_and_a_new_or_connected_one_stays() {
    let dir = dir_for("devserver");
    let mut src = source_in(&dir, "/Users/test").with_readers(readers(server_ports));
    let idle = orphan(400, "npm run dev");
    let used = orphan(401, "npm run start");
    let list = [idle, used];
    // First sight: nothing is known of what it did before, so it is not quiet yet.
    assert!(run_once(&src, &list).is_empty());
    src.set_clock(NOW + 61 * MIN);
    assert_eq!(
        run_once(&src, &list),
        vec![(400, "idle-dev-server".to_string())],
        "the one with a client connected stays"
    );
    // CPU time spent between two looks is a request served: the quiet time starts again.
    let mut busy = list.clone();
    busy[0].cpu_ms = 5_000;
    src.set_clock(NOW + 122 * MIN);
    assert!(run_once(&src, &busy).is_empty());
    let none = source_in(&dir, "/Users/test").with_readers(readers(lone_servers));
    assert!(run_once(&none, &list).is_empty(), "it listens on no port");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_simulator_no_session_used_is_ended_after_its_quiet_time() {
    let dir = dir_for("sim");
    let mut src = source_in(&dir, "/Users/test");
    let sim = orphan(
        500,
        "/Library/Developer/CoreSimulator/Devices/11111111-2222-3333-4444-555555555555/data/launchd_sim",
    );
    let list = [sim];
    assert!(run_once(&src, &list).is_empty());
    src.set_clock(NOW + 31 * MIN);
    assert_eq!(
        run_once(&src, &list),
        vec![(500, "idle-simulator".to_string())]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_quiet_headless_job_with_no_live_board_run_is_ended() {
    let dir = dir_for("headless");
    let home = dir.join("home");
    let sessions = home.join(".claude/sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(
        sessions.join("600.json"),
        r#"{"pid":600,"sessionId":"s600","entrypoint":"sdk-cli","cwd":"/elsewhere/x"}"#,
    )
    .unwrap();
    let job = orphan(600, "/usr/local/bin/node /jobs/agent.js");
    let other = orphan(601, "/usr/local/bin/node /jobs/other.js");
    let src = source_in(&dir, home.to_str().unwrap()).with_boards(vec![board("running")]);
    assert_eq!(
        run_once(&src, &[job.clone(), other]),
        vec![(600, "quiet-headless-job".to_string())],
        "only the process a session file names is a job"
    );
    let live = Board {
        runs: vec![("x".into(), "running".into())],
        worktrees: "/elsewhere".into(),
        ..board("running")
    };
    let kept = source_in(&dir, home.to_str().unwrap()).with_boards(vec![live]);
    assert!(
        run_once(&kept, std::slice::from_ref(&job)).is_empty(),
        "its run is live"
    );
    let noboard = source_in(&dir, home.to_str().unwrap());
    assert!(run_once(&noboard, &[job]).is_empty(), "no board is set");
    let _ = std::fs::remove_dir_all(&dir);
}

fn ended_session_marks(_: &[Process]) -> std::collections::HashMap<i32, SessionMarks> {
    [10, 11]
        .iter()
        .map(|p| {
            (
                *p,
                SessionMarks {
                    pid: Some(800),
                    session: Some("s-ended".into()),
                },
            )
        })
        .collect()
}

fn no_jobs(_: &[Process]) -> Option<std::collections::HashSet<i32>> {
    Some(Default::default())
}

#[test]
fn a_test_run_of_an_ended_session_is_ended_only_while_memory_is_hot() {
    let dir = dir_for("deadrun");
    let list = [
        orphan(10, "/bin/zsh -c eval 'node --test test/a.test.mjs'"),
        Process {
            ppid: 10,
            ..orphan(11, "node --test test/a.test.mjs")
        },
    ];
    let marks = Readers {
        marks: ended_session_marks,
        launchd: no_jobs,
        ..test_readers()
    };
    let mut hot = source_in(&dir, "/Users/test")
        .with_never_touch_set(false)
        .with_readers(marks);
    // Heat unread: the rule finds nothing.
    assert!(run_once(&hot, &list).is_empty());
    hot.set_heat(false, false);
    assert!(run_once(&hot, &list).is_empty(), "memory is not hot");
    hot.set_heat(true, false);
    assert_eq!(
        run_once(&hot, &list),
        vec![(11, "dead-test-runs".to_string())]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_rules_file_that_cannot_be_read_or_switches_a_rule_off_stops_the_rule() {
    let leftover = orphan(700, "node --test planted-finished.test.mjs");
    let dir = dir_for("rulesjson");
    std::fs::write(dir.join("rules.json"), "not json").unwrap();
    let broken = source_in(&dir, "/Users/test").with_settings(&dir, Vec::new());
    assert!(run_once(&broken, std::slice::from_ref(&leftover)).is_empty());
    std::fs::write(dir.join("rules.json"), "{}").unwrap();
    let plain = source_in(&dir, "/Users/test").with_settings(&dir, Vec::new());
    assert_eq!(
        run_once(&plain, std::slice::from_ref(&leftover)),
        vec![(700, "orphan-test-run".to_string())]
    );
    std::fs::write(
        dir.join("rules.json"),
        r#"{"orphan-test-run":{"on":false}}"#,
    )
    .unwrap();
    let off = source_in(&dir, "/Users/test").with_settings(&dir, Vec::new());
    assert!(run_once(&off, &[leftover]).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

// ── The rules that read open files and memory: idle-tool-servers and runaway-agent-command ─────────────────────────

fn sized(pid: i32, ppid: i32, mb: u64, command: &str) -> Process {
    Process {
        ppid,
        started_ms: 1_000 + pid as i64,
        footprint_kb: mb * 1024,
        ..orphan(pid, command)
    }
}

fn tool_files(
    _: &[Process],
) -> std::collections::HashMap<i32, Vec<swarmjanitor::shapes::OpenFile>> {
    let used = swarmjanitor::shapes::OpenFile {
        kind: "IPv4".into(),
        dev: "0x1".into(),
        name: "127.0.0.1:1->127.0.0.1:2".into(),
    };
    [(11, vec![used]), (12, Vec::new())].into()
}

#[test]
fn an_idle_tool_server_copy_is_ended_while_the_mac_is_hot_and_the_one_that_connected_stays() {
    let dir = dir_for("toolserver");
    let cmd = "node /opt/tools/files-server";
    let list = [
        sized(5, 1, 10, "/opt/tools/codex"),
        sized(11, 5, 10, cmd),
        sized(12, 5, 10, cmd),
    ];
    let readers = Readers {
        open_files: tool_files,
        ..test_readers()
    };
    let mut src = source_in(&dir, "/Users/test")
        .with_never_touch_set(false)
        .with_readers(readers);
    assert!(run_once(&src, &list).is_empty(), "heat unread");
    src.set_heat(false, false);
    assert!(run_once(&src, &list).is_empty(), "the Mac is cool");
    src.set_heat(true, false);
    assert_eq!(
        run_once(&src, &list),
        vec![(12, "idle-tool-servers".to_string())]
    );
    // A copy no one else shares a command line with is never judged idle, and a user never-touch list keeps all.
    let lone = [list[0].clone(), list[1].clone()];
    assert!(run_once(&src, &lone).is_empty());
    let listed = source_in(&dir, "/Users/test")
        .with_readers(readers)
        .with_never_touch_set(true);
    let mut listed = listed;
    listed.set_heat(true, false);
    assert!(run_once(&listed, &list).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

fn unsaved_checkout() -> std::path::PathBuf {
    std::env::temp_dir().join("sj-loop-runaway-unsaved")
}

#[test]
fn a_runaway_agent_command_is_ended_only_after_memory_stayed_critical_and_only_with_no_unsaved_work(
) {
    let dir = dir_for("runaway");
    let unsaved = unsaved_checkout();
    std::fs::create_dir_all(unsaved.join(".git")).unwrap();
    let list = [
        sized(100, 1, 50, "/opt/tools/codex"),
        sized(110, 100, 1, "/bin/zsh -c run"),
        sized(111, 110, 550, "node /srv/leak.mjs"),
        sized(120, 100, 1, "/bin/zsh -c other"),
        sized(121, 120, 500, "node /srv/work.mjs"),
        sized(130, 100, 1, "/bin/zsh -c small"),
        sized(131, 130, 100, "node /srv/small.mjs"),
    ];
    fn here(pid: i32) -> Option<String> {
        match pid {
            121 => Some(unsaved_checkout().to_string_lossy().into_owned()),
            _ => Some("/sj-no-checkout".into()),
        }
    }
    let readers = Readers {
        total_mb: || Some(1000.0),
        cwd: here,
        git: |p| {
            if p.ends_with("sj-loop-runaway-unsaved") {
                swarmjanitor::types::GitAnswer::Dirty
            } else {
                swarmjanitor::types::GitAnswer::Clean
            }
        },
        launchd: no_jobs,
        ..test_readers()
    };
    let mut src = source_in(&dir, "/Users/test")
        .with_never_touch_set(false)
        .with_readers(readers);
    assert!(run_once(&src, &list).is_empty(), "memory is not critical");
    src.set_critical_since(Some(NOW - 5_000));
    assert!(
        run_once(&src, &list).is_empty(),
        "critical for 5 seconds only"
    );
    src.set_critical_since(Some(NOW - 30_000));
    assert_eq!(
        run_once(&src, &list),
        vec![(111, "runaway-agent-command".to_string())],
        "the command with unsaved work and the small one stay"
    );
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&unsaved);
}

// ── The bulk rules, and a user never-touch list with patterns ───────────────────────────────────────────────────────

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use swarmjanitor::act::Os;
use swarmjanitor::clean::Cleaner;
use swarmjanitor::json::{self, Json};
use swarmjanitor::sys::{Priority, Sent};

type Calls = Rc<RefCell<Vec<String>>>;

/// A system with a process list that records each signal and priority change it is asked for.
struct Fake {
    list: Rc<RefCell<Vec<Process>>>,
    calls: Calls,
}

impl Os for Fake {
    fn processes(&mut self) -> Option<Vec<Process>> {
        Some(self.list.borrow().clone())
    }
    fn signal(&mut self, pid: i32, sig: i32) -> Sent {
        self.calls.borrow_mut().push(format!("signal {pid} {sig}"));
        Sent::Sent
    }
    fn priority(&mut self, pid: i32, how: Priority) -> Sent {
        self.calls
            .borrow_mut()
            .push(format!("priority {pid} {how:?}"));
        Sent::Sent
    }
    fn alive(&mut self, pid: i32) -> bool {
        self.list.borrow().iter().any(|p| p.pid == pid)
    }
    fn sleep(&mut self, _ms: u64) {}
    fn usage(&mut self, _pid: i32) -> Option<(u64, u64)> {
        Some((0, 0))
    }
}

fn no_listeners(_: &[Process]) -> HashSet<i32> {
    HashSet::new()
}

fn no_cwd(_: i32) -> Option<String> {
    None
}

/// One turn of the loop's process question with the act of the loop: the `act` lines it writes.
fn turn(src: &LookSource, cleaner: &mut Cleaner, all: &[Process]) -> Vec<Json> {
    let mut lines = Vec::new();
    src.judge_processes_with(
        &[],
        all.to_vec(),
        &mut |_| OwnerAnswer::Unknown,
        &mut |p, v| {
            let why = match v {
                Verdict::Remove(w) | Verdict::Pause(w) | Verdict::Keep(w) => w,
            };
            if let Some(line) = cleaner.act_process(p, v, rule_of_why(why), NOW) {
                lines.push(json::parse(&line).unwrap().get("act").unwrap().clone());
            }
        },
    );
    lines
}

fn field(line: &Json, key: &str) -> String {
    line.get(key)
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_string()
}

fn act_state(dir: &std::path::Path, all: &[Process]) -> (Cleaner, Calls) {
    std::fs::write(dir.join("settings.json"), "{\"engine\":\"rust\"}\n").unwrap();
    let calls = Calls::default();
    let os = Fake {
        list: Rc::new(RefCell::new(all.to_vec())),
        calls: calls.clone(),
    };
    (Cleaner::new(dir, NOW).with_os(Box::new(os)), calls)
}

const BULK_RULES_JSON: &str = r#"{
  "lower-bulk-work":{"marks":{"bulk":"^planted-bulk-","neverTouch":"^planted-bulk-keep"}},
  "pause-bulk-work":{"marks":{"bulk":"^planted-bulk-","neverTouch":"^planted-bulk-keep","pauseForeground":true}},
  "resume-bulk-work":{"marks":{"bulk":"^planted-bulk-","neverTouch":"^planted-bulk-keep"}}
}"#;

fn bulk_source(dir: &std::path::Path) -> LookSource {
    std::fs::write(dir.join("rules.json"), BULK_RULES_JSON).unwrap();
    let readers = Readers {
        listening: no_listeners,
        cwd: no_cwd,
        ..test_readers()
    };
    source_in(dir, "/Users/test")
        .with_settings(dir, Vec::new())
        .with_readers(readers)
}

#[test]
fn a_planted_bulk_run_is_lowered_and_paused_while_hot_and_the_run_with_a_never_touch_process_is_left(
) {
    let dir = dir_for("bulk-hot");
    let run = orphan(800, "planted-bulk-run");
    let keep = orphan(801, "planted-bulk-keep");
    let all = [run.clone(), keep.clone()];
    let (mut cleaner, calls) = act_state(&dir, &all);
    let mut src = bulk_source(&dir);
    assert!(
        turn(&src, &mut cleaner, &all).is_empty(),
        "heat unread: nothing is asked"
    );
    src.set_heat(false, true);
    let lines = turn(&src, &mut cleaner, &all);
    let acts: Vec<(String, String, String)> = lines
        .iter()
        .map(|l| (field(l, "act"), field(l, "rule"), field(l, "target")))
        .collect();
    assert_eq!(
        acts,
        vec![
            (
                "lower".into(),
                "lower-bulk-work".into(),
                "800 (planted-bulk-run)".into()
            ),
            (
                "pause".into(),
                "pause-bulk-work".into(),
                "800 (planted-bulk-run)".into()
            ),
        ]
    );
    assert!(lines
        .iter()
        .all(|l| l.get("done").and_then(Json::as_bool) == Some(true)));
    assert_eq!(
        *calls.borrow(),
        vec![
            "priority 800 Lowest".to_string(),
            "signal 800 17".to_string()
        ]
    );
    // The same turn again lowers nothing twice.
    calls.borrow_mut().clear();
    let again = turn(&src, &mut cleaner, &all);
    assert!(again.iter().all(|l| field(l, "act") != "lower"));
    assert!(!calls.borrow().iter().any(|c| c.starts_with("priority")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_planted_paused_bulk_run_is_resumed_when_the_mac_is_cool_and_the_one_with_a_never_touch_process_stays(
) {
    let dir = dir_for("bulk-cool");
    let stopped = |pid, cmd| Process {
        stopped: true,
        ..orphan(pid, cmd)
    };
    let all = [
        stopped(810, "planted-bulk-run"),
        stopped(811, "planted-bulk-keep"),
    ];
    let (mut cleaner, calls) = act_state(&dir, &all);
    let mut src = bulk_source(&dir);
    src.set_heat(false, true);
    let hot: Vec<String> = turn(&src, &mut cleaner, &all)
        .iter()
        .map(|l| field(l, "act"))
        .collect();
    assert!(!hot.contains(&"resume".to_string()), "hot: no resume");
    calls.borrow_mut().clear();
    src.set_heat(false, false);
    let lines = turn(&src, &mut cleaner, &all);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(field(&lines[0], "act"), "resume");
    assert_eq!(field(&lines[0], "rule"), "resume-bulk-work");
    assert_eq!(field(&lines[0], "target"), "810 (planted-bulk-run)");
    assert_eq!(*calls.borrow(), vec!["signal 810 19".to_string()]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_bulk_rule_with_no_bulk_list_asks_nothing() {
    let dir = dir_for("bulk-none");
    let all = [orphan(820, "planted-bulk-run")];
    let (mut cleaner, calls) = act_state(&dir, &all);
    let mut src = source_in(&dir, "/Users/test").with_never_touch_set(false);
    src.set_heat(false, true);
    assert!(turn(&src, &mut cleaner, &all).is_empty());
    assert!(calls.borrow().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

fn two_groups_files(
    _: &[Process],
) -> std::collections::HashMap<i32, Vec<swarmjanitor::shapes::OpenFile>> {
    let used = swarmjanitor::shapes::OpenFile {
        kind: "IPv4".into(),
        dev: "0x1".into(),
        name: "127.0.0.1:1->127.0.0.1:2".into(),
    };
    [
        (11, vec![used.clone()]),
        (12, Vec::new()),
        (21, vec![used]),
        (22, Vec::new()),
    ]
    .into()
}

#[test]
fn a_never_touch_pattern_keeps_the_process_it_matches_and_the_rule_ends_the_one_it_does_not() {
    let dir = dir_for("never-pattern");
    let (plain, kept) = (
        "node /opt/tools/files-server",
        "node /opt/keepme/files-server",
    );
    let list = [
        sized(5, 1, 10, "/opt/tools/codex"),
        sized(11, 5, 10, plain),
        sized(12, 5, 10, plain),
        sized(21, 5, 10, kept),
        sized(22, 5, 10, kept),
    ];
    let readers = Readers {
        open_files: two_groups_files,
        ..test_readers()
    };
    let rules = |text: &str| {
        std::fs::write(dir.join("rules.json"), text).unwrap();
        let mut src = source_in(&dir, "/Users/test")
            .with_settings(&dir, Vec::new())
            .with_readers(readers);
        src.set_heat(true, false);
        src
    };
    // No list: both idle copies are ended.
    let both = run_once(&rules("{}"), &list);
    assert_eq!(
        both,
        vec![
            (12, "idle-tool-servers".to_string()),
            (22, "idle-tool-servers".to_string())
        ]
    );
    // A pattern: the copy it matches stays, and the one it does not match is still asked.
    let some = run_once(
        &rules(r#"{"idle-tool-servers":{"marks":{"neverTouch":"keepme"}}}"#),
        &list,
    );
    assert_eq!(some, vec![(12, "idle-tool-servers".to_string())]);
    // A list as a JSON array of patterns reads the same way.
    let array = run_once(
        &rules(r#"{"idle-tool-servers":{"marks":{"neverTouch":"[\"^node /opt/keepme/\"]"}}}"#),
        &list,
    );
    assert_eq!(array, vec![(12, "idle-tool-servers".to_string())]);
    // A pattern this matcher cannot read keeps every process.
    let odd = run_once(
        &rules(r#"{"idle-tool-servers":{"marks":{"neverTouch":"keep{2}"}}}"#),
        &list,
    );
    assert!(odd.is_empty());
    // The list of another rule does not keep this rule's processes.
    let other = run_once(
        &rules(r#"{"dead-test-runs":{"marks":{"neverTouch":"keepme"}}}"#),
        &list,
    );
    assert_eq!(other, both);
    let _ = std::fs::remove_dir_all(&dir);
}

// ── A job launchd runs is kept by every rule ────────────────────────────────────────────────────────────────────────

fn the_planted_job(_: &[Process]) -> Option<std::collections::HashSet<i32>> {
    Some([300].into())
}

static ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn the_planted_job_counted(p: &[Process]) -> Option<std::collections::HashSet<i32>> {
    ASKED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    the_planted_job(p)
}

#[test]
fn a_job_launchd_runs_is_kept_by_a_rule_that_names_it_and_a_real_leftover_beside_it_goes() {
    let dir = dir_for("job-kept");
    let job = orphan(300, "npx -y @planted/files-server");
    let under = Process {
        ppid: 300,
        ..orphan(301, "npx -y @planted/other-server")
    };
    let leftover = orphan(310, "npx -y @planted/leftover-server");
    let list = [job, under, leftover];
    let readers = Readers {
        launchd: the_planted_job_counted,
        ..test_readers()
    };
    let src = source_in(&dir, "/Users/test").with_readers(readers);
    // No rule would act on an empty list: launchd is not asked.
    assert!(run_once(&src, &[]).is_empty());
    assert_eq!(ASKED.load(std::sync::atomic::Ordering::SeqCst), 0);
    let got = run_once(&src, &list);
    assert_eq!(got, vec![(310, "unconnected-tool-server".to_string())]);
    assert_eq!(
        ASKED.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "asked once a look"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn launchctl_text_names_the_job_itself_and_no_text_or_an_empty_list_is_no_answer() {
    // A leftover started by an app carries the app's label but is no line of `launchctl list`: only the job is kept.
    let text = "PID\tStatus\tLabel\n300\t0\tcom.planted.job\n-\t0\tcom.planted.idle\n";
    let jobs = swarmjanitor::lookloop::jobs_from_text(text).unwrap();
    assert!(jobs.contains(&300) && !jobs.contains(&310));
    assert!(swarmjanitor::lookloop::jobs_from_text("PID\tStatus\tLabel\n").is_none());
    assert!(swarmjanitor::lookloop::jobs_from_text("").is_none());
}
