//! The recorded cases of `test/cases/*.json`: what the Node engine judges, as data. Each process case whose rule is
//! ported must give the same verdict, act and reason here. A rule not ported must keep every item it is given.

use std::fs;

use swarmjanitor::bulk::{self, Marks};
use swarmjanitor::json::{self, Json};
use swarmjanitor::owners::board::Board;
use swarmjanitor::owners::SessionMarks;
use swarmjanitor::rulejudge::{judge_process, not_ported, rule, HeadlessJob, Look};
use swarmjanitor::shapes::{find, ported, FindCtx, OpenFile};
use swarmjanitor::types::{Process, Verdict};

const NOW: i64 = 1_800_000_000_000;
const MINUTE: i64 = 60_000;
const USER: u32 = 501;

fn cases() -> Vec<Json> {
    // `SJ_CASES_DIR` names a folder of random cases the Node engine judged (ops/fuzz-engines.mjs): they are read in its place.
    let own = std::env::var("SJ_CASES_DIR").ok();
    let dir = own
        .as_deref()
        .unwrap_or(concat!(env!("CARGO_MANIFEST_DIR"), "/../test/cases"));
    let mut files: Vec<_> = fs::read_dir(dir)
        .expect("test/cases")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    files
        .iter()
        .flat_map(|f| {
            json::parse(&fs::read_to_string(f).expect("read"))
                .expect("valid json")
                .arr()
                .to_vec()
        })
        .collect()
}

fn world(c: &Json) -> Vec<Process> {
    let now = c
        .get("now")
        .and_then(Json::as_f64)
        .map_or(NOW, |n| n as i64);
    c.get("processes")
        .map(Json::arr)
        .unwrap_or(&[])
        .iter()
        .map(|p| {
            let age = p.get("ageMinutes").and_then(Json::as_f64).unwrap_or(120.0);
            let other = p.get("other").and_then(Json::as_bool).unwrap_or(false);
            Process {
                pid: p.get("pid").and_then(Json::as_f64).unwrap_or(0.0) as i32,
                ppid: p.get("ppid").and_then(Json::as_f64).unwrap_or(0.0) as i32,
                uid: if other { USER + 1 } else { USER },
                started_ms: now - (age * MINUTE as f64) as i64,
                footprint_kb: p
                    .get("mb")
                    .and_then(Json::as_f64)
                    .map_or(0, |m| m as u64 * 1024),
                stopped: p
                    .get("state")
                    .and_then(Json::as_str)
                    .is_some_and(|s| s.starts_with('T')),
                command: p
                    .get("command")
                    .and_then(Json::as_str)
                    .unwrap_or("")
                    .to_string(),
                ..Process::default()
            }
        })
        .collect()
}

fn heat(c: &Json, key: &str) -> bool {
    c.get("heat")
        .and_then(|h| h.get(key))
        .and_then(Json::as_bool)
        .unwrap_or(false)
}

/// The recorded open files of each process; a case that records none leaves them unread.
fn open_files(c: &Json) -> Option<std::collections::HashMap<i32, Vec<OpenFile>>> {
    let Json::Obj(m) = c.get("openFiles")? else {
        return None;
    };
    Some(
        m.iter()
            .map(|(k, v)| {
                let s =
                    |f: &Json, n: &str| f.get(n).and_then(Json::as_str).unwrap_or("").to_string();
                let files = v
                    .arr()
                    .iter()
                    .map(|f| OpenFile {
                        kind: s(f, "type"),
                        dev: s(f, "dev"),
                        name: s(f, "name"),
                    })
                    .collect();
                (k.parse().unwrap(), files)
            })
            .collect(),
    )
}

/// The recorded session marks of each process.
fn marks(c: &Json) -> std::collections::HashMap<i32, SessionMarks> {
    let Some(Json::Obj(m)) = c.get("owners") else {
        return Default::default();
    };
    m.iter()
        .map(|(k, v)| {
            (
                k.parse().unwrap(),
                SessionMarks {
                    pid: v.get("pid").and_then(Json::as_f64).map(|n| n as i32),
                    session: v.get("session").and_then(Json::as_str).map(str::to_string),
                },
            )
        })
        .collect()
}

fn look(c: &Json, procs: Vec<Process>) -> Look {
    let mut tcp = std::collections::HashMap::new();
    if let Some(Json::Obj(m)) = c.get("tcp") {
        for (k, v) in m {
            let flag = |n: &str| v.get(n).and_then(Json::as_f64).unwrap_or(0.0) != 0.0;
            tcp.insert(k.parse().unwrap(), (flag("listening"), flag("connected")));
        }
    }
    let quiet = c.get("quietMinutes").and_then(Json::as_f64).unwrap_or(0.0);
    let quiet_ms = procs
        .iter()
        .map(|p| (p.pid, (quiet * MINUTE as f64) as i64))
        .collect();
    let boards = c
        .get("boards")
        .map(Json::arr)
        .unwrap_or(&[])
        .iter()
        .map(|b| Board {
            worktrees: b
                .get("worktrees")
                .and_then(Json::as_str)
                .unwrap_or("")
                .into(),
            work: None,
            runs: b
                .get("runs")
                .map(Json::arr)
                .unwrap_or(&[])
                .iter()
                .map(|r| {
                    (
                        r.get("id").and_then(Json::as_str).unwrap_or("").to_string(),
                        r.get("state")
                            .and_then(Json::as_str)
                            .unwrap_or("")
                            .to_string(),
                    )
                })
                .collect(),
            tickets: Vec::new(),
        })
        .collect();
    let headless = c
        .get("headless")
        .map(Json::arr)
        .unwrap_or(&[])
        .iter()
        .map(|h| {
            let pid = h.get("pid").and_then(Json::as_f64).unwrap() as i32;
            let wrote = h
                .get("wroteMinutesAgo")
                .and_then(Json::as_f64)
                .unwrap_or(0.0);
            let started = procs
                .iter()
                .find(|p| p.pid == pid)
                .map_or(0, |p| p.started_ms);
            let now = c
                .get("now")
                .and_then(Json::as_f64)
                .map_or(NOW, |n| n as i64);
            let quiet_ms = (now - started).min((wrote * MINUTE as f64) as i64);
            let cwd = h.get("cwd").and_then(Json::as_str).map(str::to_string);
            (pid, HeadlessJob { cwd, quiet_ms })
        })
        .collect();
    let watched = procs
        .iter()
        .filter(|p| {
            c.get("processes")
                .map(Json::arr)
                .unwrap_or(&[])
                .iter()
                .any(|q| {
                    q.get("pid").and_then(Json::as_f64) == Some(p.pid as f64)
                        && q.get("state")
                            .and_then(Json::as_str)
                            .is_some_and(|s| s.contains('+'))
                })
                || c.get("foreground")
                    .map(Json::arr)
                    .unwrap_or(&[])
                    .iter()
                    .any(|f| f.as_f64() == Some(p.pid as f64))
        })
        .map(|p| p.pid)
        .collect();
    let text = |n: &str| {
        c.get("marks")
            .and_then(|m| m.get(n))
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_string()
    };
    // `runaway-agent-command`: how long memory has been critical, the Mac's memory, and the folder each command runs in
    // (a plain folder in no checkout; "dirty" is a checkout with local changes; "unknown" cannot be read).
    let now = c
        .get("now")
        .and_then(Json::as_f64)
        .map_or(NOW, |n| n as i64);
    let mut cwds = std::collections::HashMap::new();
    let mut checkout_git = std::collections::HashMap::new();
    if c.get("rule").and_then(Json::as_str) == Some("runaway-agent-command") {
        let given = c.get("cwd");
        for p in &procs {
            let how = given
                .and_then(|g| g.get(&p.pid.to_string()))
                .and_then(Json::as_str)
                .unwrap_or("plain");
            match how {
                "unknown" => {}
                "dirty" => {
                    let d =
                        std::env::temp_dir().join(format!("sj-case-dirty-{}", std::process::id()));
                    std::fs::create_dir_all(d.join(".git")).unwrap();
                    let d = d.to_string_lossy().to_string();
                    checkout_git.insert(d.clone(), swarmjanitor::types::GitAnswer::Dirty);
                    cwds.insert(p.pid, d);
                }
                _ => {
                    cwds.insert(p.pid, "/sj-case-no-checkout".to_string());
                }
            }
        }
    }
    Look {
        critical_since_ms: c
            .get("criticalSeconds")
            .and_then(Json::as_f64)
            .map(|s| now - (s * 1000.0) as i64),
        total_mb: c.get("totalMb").and_then(Json::as_f64),
        cwds,
        checkout_git,
        bulk_marks: Some(Marks {
            bulk: text("bulk"),
            never_touch: text("neverTouch"),
            lower_only: None,
            lower_only_under: text("lowerOnlyUnder"),
            pause_foreground: false,
        }),
        heat: Some((heat(c, "memHot"), heat(c, "cpuHot"))),
        listening: Some(Default::default()),
        watched,
        boards,
        headless,
        tcp,
        quiet_ms,
        procs: Some(procs),
        marks: Some(marks(c)),
        launchd_pids: Some(Default::default()),
        sessions_readable: true,
        mem_long: c.get("memSpell").and_then(Json::as_bool).unwrap_or(false),
        user_id: Some(USER),
        now_ms: c
            .get("now")
            .and_then(Json::as_f64)
            .map_or(NOW, |n| n as i64),
        home: "/Users/test".into(),
        ..Look::default()
    }
}

/// One ported process case against the verdict Node gave it: how many verdicts it held. Panics when they differ.
fn check_process_case(c: &Json) -> usize {
    let mut ran = 0;
    let name = c.get("rule").and_then(Json::as_str).unwrap();
    if !ported().contains(&name) {
        return 0;
    }
    let id = c.get("id").and_then(Json::as_str).unwrap();
    let procs = world(c);
    let l = look(c, procs.clone());
    let ctx = FindCtx {
        scratch_root: Some("/var/scratch/claude-501".into()),
        temp_roots: vec!["/tmp".into()],
        boards: l.boards.clone(),
        headless_pids: l.headless.keys().copied().collect(),
        hot: heat(c, "memHot") || heat(c, "cpuHot"),
        now_ms: l.now_ms,
        idle_minutes: 10.0,
        open_files: open_files(c),
        never: Default::default(),
        mem_hot: heat(c, "memHot"),
        marks: l.marks.clone(),
        launchd_pids: l.launchd_pids.clone(),
        critical_since_ms: l.critical_since_ms,
        total_mb: l.total_mb,
    };
    let found = if name.ends_with("-bulk-work") {
        bulk::find(name, &procs, l.bulk_marks.as_ref().unwrap(), &l)
    } else {
        find(name, &procs, &ctx)
    };
    for e in c.get("expect").unwrap().arr() {
        let pid = e.get("pid").and_then(Json::as_f64).unwrap() as i32;
        let p = found
            .iter()
            .find(|p| p.pid == pid)
            .unwrap_or_else(|| panic!("{id}: {pid} is not found"));
        let got = judge_process(name, p, &l);
        match e.get("verdict").and_then(Json::as_str).unwrap() {
            "go" => {
                assert!(
                    matches!(got, Verdict::Remove(_)),
                    "{id}: {pid} gave {got:?}"
                );
                assert_eq!(
                    e.get("act").and_then(Json::as_str),
                    Some(rule(name).unwrap().act.as_str()),
                    "{id}"
                );
            }
            _ => assert_eq!(
                got,
                Verdict::Keep(
                    // Node reads the checkout itself and says it has no remote; Rust is handed git's answer.
                    match e.get("reason").and_then(Json::as_str).unwrap() {
                        "unsaved work: a git checkout with no remote" => {
                            "unsaved work: a git checkout with local changes"
                        }
                        r => r,
                    }
                    .to_string()
                ),
                "{id}: {pid}"
            ),
        }
        ran += 1;
    }
    let mut left: Vec<i32> = procs
        .iter()
        .map(|p| p.pid)
        .filter(|pid| !found.iter().any(|f| f.pid == *pid))
        .collect();
    left.sort();
    let want: Vec<i32> = c
        .get("left")
        .unwrap()
        .arr()
        .iter()
        .map(|v| v.as_f64().unwrap() as i32)
        .collect();
    assert_eq!(left, want, "{id}: the processes the rule leaves");
    ran
}

#[test]
fn every_ported_process_case_gives_the_verdict_rule_and_reason_of_node() {
    let mut ran = 0;
    let mut failed = Vec::new();
    // Random cases (`SJ_CASES_DIR`) are all run and every difference is named; the recorded ones stop at the first.
    let many = std::env::var("SJ_CASES_DIR").is_ok();
    std::panic::set_hook(Box::new(|_| {}));
    for c in cases().iter().filter(|c| c.get("tree").is_none()) {
        if !many {
            ran += check_process_case(c);
            continue;
        }
        match std::panic::catch_unwind(|| check_process_case(c)) {
            Ok(n) => ran += n,
            Err(e) => failed.push(
                e.downcast_ref::<String>()
                    .cloned()
                    .unwrap_or_else(|| "a difference".to_string()),
            ),
        }
    }
    let _ = std::panic::take_hook();
    if many {
        println!(
            "{ran} process verdicts agree, {} cases differ",
            failed.len()
        );
    }
    assert!(
        failed.is_empty(),
        "{} cases differ:\n{}",
        failed.len(),
        failed.join("\n")
    );

    assert!(ran >= 30, "the cases ran: {ran}");
}

#[test]
fn a_rule_not_ported_keeps_every_process_it_is_given() {
    let names = not_ported();
    assert!(!names.contains(&"worktrees") && !names.contains(&"dead-test-runs"));
    for c in cases().iter().filter(|c| c.get("tree").is_none()) {
        let name = c.get("rule").and_then(Json::as_str).unwrap();
        if ported().contains(&name) {
            continue;
        }
        let procs = world(c);
        let l = look(c, procs.clone());
        for p in &procs {
            assert!(
                judge_process(name, p, &l).is_keep(),
                "{name}: {} must stay",
                p.pid
            );
        }
    }
}
