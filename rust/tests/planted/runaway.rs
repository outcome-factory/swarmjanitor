//! The planted leftovers of `runaway-agent-command` on the Rust judge: a command an agent's shell started that holds
//! over 40 percent of the memory while memory is critical goes; the same command in a checkout with unsaved work, and a
//! small command beside it, are kept. Processes are listed by hand: nothing is started and nothing is ended.

use std::collections::{HashMap, HashSet};

use swarmjanitor::rulejudge::{judge_process, Look};
use swarmjanitor::shapes::{find, FindCtx};
use swarmjanitor::types::{GitAnswer, Process, Verdict};

fn proc(pid: i32, ppid: i32, mb: u64, command: &str) -> Process {
    Process {
        pid,
        ppid,
        uid: 501,
        started_ms: 1_000 + pid as i64,
        footprint_kb: mb * 1024,
        cpu_ms: 0,
        stopped: false,
        command: command.to_string(),
    }
}

#[test]
fn the_planted_runaway_command_goes_and_the_one_with_unsaved_work_or_a_small_one_is_kept() {
    let root = std::env::temp_dir().join(format!("sj-planted-runaway-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (saved, unsaved) = (root.join("saved"), root.join("unsaved"));
    for d in [&saved, &unsaved] {
        std::fs::create_dir_all(d.join(".git")).unwrap();
    }
    let (saved, unsaved) = (
        saved.to_string_lossy().to_string(),
        unsaved.to_string_lossy().to_string(),
    );
    // A made-up agent with three shells: one runs the runaway, one a large command with unsaved work, one a small one.
    let procs = vec![
        proc(100, 1, 50, "/opt/tools/codex"),
        proc(110, 100, 1, "/bin/zsh -c run"),
        proc(111, 110, 550, "node /srv/leak.mjs"),
        proc(120, 100, 1, "/bin/zsh -c other"),
        proc(121, 120, 500, "node /srv/work.mjs"),
        proc(130, 100, 1, "/bin/zsh -c small"),
        proc(131, 130, 100, "node /srv/small.mjs"),
    ];
    let now = 1_000_000;
    let ctx = FindCtx {
        critical_since_ms: Some(now - 30_000),
        total_mb: Some(1000.0),
        ..FindCtx::default()
    };
    let found = find("runaway-agent-command", &procs, &ctx);
    let big: Vec<i32> = found.iter().map(|p| p.pid).collect();
    assert_eq!(big, vec![111, 121], "the small command is not found");
    let look = Look {
        procs: Some(procs.clone()),
        sessions_readable: true,
        user_id: Some(501),
        now_ms: now,
        home: "/home/someone".into(),
        launchd_pids: Some(HashSet::new()),
        critical_since_ms: Some(now - 30_000),
        total_mb: Some(1000.0),
        cwds: HashMap::from([(111, saved.clone()), (121, unsaved.clone())]),
        checkout_git: HashMap::from([(saved, GitAnswer::Clean), (unsaved, GitAnswer::Dirty)]),
        ..Look::default()
    };
    let verdict = |look: &Look, pid: i32| {
        judge_process(
            "runaway-agent-command",
            found.iter().find(|p| p.pid == pid).unwrap(),
            look,
        )
    };
    let gone = verdict(&look, 111);
    let kept = verdict(&look, 121);
    // Memory critical for less than 20 seconds keeps the runaway too.
    let mut calm = look.clone();
    calm.critical_since_ms = Some(now - 5_000);
    let still = verdict(&calm, 111);
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        matches!(&gone, Verdict::Remove(w) if w.contains("holds 550 MB, 55 percent")),
        "{gone:?}"
    );
    assert!(
        kept.is_keep() && format!("{kept:?}").contains("unsaved work"),
        "{kept:?}"
    );
    assert!(still.is_keep(), "{still:?}");
    println!("planted-pass runaway-agent-command");
}
