//! The loop's process question asks the process rules of `src/facts.json`: an open app, a launchd service and a
//! database that no rule names are never signalled, and one finished leftover for each rule the loop can read is ended.

use swarmjanitor::clean::rule_of_why;
use swarmjanitor::lookloop::LookSource;
use swarmjanitor::types::{OwnerAnswer, Process, Verdict};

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
}

/// What the loop would act on: every verdict that is not a keep, with the rule it names.
fn acted(all: Vec<Process>, candidates: &[Process]) -> Vec<(i32, String)> {
    let dir = std::env::temp_dir().join(format!("sj-loop-rules-{}", std::process::id()));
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
