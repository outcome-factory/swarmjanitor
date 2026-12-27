//! Planted pairs for the two process rules that need more than a command line: a finished item the Rust judge
//! removes and a live item it keeps. The process lists are built here (made-up pids and commands), because the state
//! these rules read (session marks, open files) is what the plant sets.

use std::collections::{HashMap, HashSet};

use swarmjanitor::owners::SessionMarks;
use swarmjanitor::rulejudge::{judge_process, Look};
use swarmjanitor::shapes::{find, FindCtx, OpenFile};
use swarmjanitor::types::{Process, Verdict};

const NOW: i64 = 1_800_000_000_000;

fn at(pid: i32, ppid: i32, cmd: &str, minutes_ago: i64) -> Process {
    Process {
        pid,
        ppid,
        uid: 501,
        started_ms: NOW - minutes_ago * 60_000,
        command: cmd.into(),
        ..Process::default()
    }
}

fn look(procs: &[Process]) -> Look {
    Look {
        procs: Some(procs.to_vec()),
        sessions_readable: true,
        user_id: Some(501),
        now_ms: NOW,
        home: "/Users/test".into(),
        ..Look::default()
    }
}

#[test]
fn the_planted_run_of_an_ended_session_goes_and_the_run_of_a_live_one_is_kept() {
    // Run 11 belongs to a session whose process (800) is gone; run 21 to one whose process (900) runs.
    let procs = vec![
        at(900, 1, "/opt/tools/agent-session", 600),
        at(10, 1, "/bin/zsh -c eval 'node --test test/a.test.mjs'", 60),
        at(11, 10, "node --test test/a.test.mjs", 60),
        at(20, 1, "/bin/zsh -c eval 'node --test test/b.test.mjs'", 60),
        at(21, 20, "node --test test/b.test.mjs", 60),
    ];
    let mark = |pid: i32, session: &str| SessionMarks {
        pid: Some(pid),
        session: Some(session.into()),
    };
    let marks: HashMap<i32, SessionMarks> = HashMap::from([
        (10, mark(800, "s-ended")),
        (11, mark(800, "s-ended")),
        (20, mark(900, "s-live")),
        (21, mark(900, "s-live")),
    ]);
    let ctx = FindCtx {
        mem_hot: true,
        marks: Some(marks.clone()),
        launchd_pids: Some(HashSet::new()),
        ..FindCtx::default()
    };
    let mut l = look(&procs);
    l.marks = Some(marks);
    l.launchd_pids = Some(HashSet::new());
    let found = find("dead-test-runs", &procs, &ctx);
    let fin = found
        .iter()
        .find(|p| p.pid == 11)
        .expect("finished run found");
    let verdict = judge_process("dead-test-runs", fin, &l);
    assert!(matches!(verdict, Verdict::Remove(_)), "{verdict:?}");
    match found.iter().find(|p| p.pid == 21) {
        None => {}
        Some(p) => assert!(judge_process("dead-test-runs", p, &l).is_keep()),
    }
    assert!(
        found.iter().all(|p| p.pid != 21),
        "the live run is not found"
    );
    println!("planted-pass dead-test-runs");
}

#[test]
fn the_planted_idle_tool_server_goes_and_the_one_that_connected_is_kept() {
    let cmd = "node /opt/tools/files-server";
    let procs = vec![
        at(5, 1, "codex", 300),
        at(11, 5, cmd, 120),
        at(12, 5, cmd, 120),
    ];
    let mut files = HashMap::new();
    files.insert(
        11,
        vec![OpenFile {
            kind: "IPv4".into(),
            dev: "0x1".into(),
            name: "127.0.0.1:1->127.0.0.1:2".into(),
        }],
    );
    files.insert(12, Vec::new());
    let ctx = FindCtx {
        hot: true,
        now_ms: NOW,
        idle_minutes: 10.0,
        open_files: Some(files),
        ..FindCtx::default()
    };
    let found = find("idle-tool-servers", &procs, &ctx);
    let l = look(&procs);
    let fin = found.iter().find(|p| p.pid == 12).expect("idle copy found");
    let verdict = judge_process("idle-tool-servers", fin, &l);
    assert!(matches!(verdict, Verdict::Remove(_)), "{verdict:?}");
    assert!(
        found.iter().all(|p| p.pid != 11),
        "the connected copy is not found"
    );
    println!("planted-pass idle-tool-servers");
}
