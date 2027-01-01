//! What no rule may remove: a folder that holds items with their own rules, Claude's folders, git copies in a test
//! folder, loose lock files, and the idle days the user set.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use swarmjanitor::candset::CandSet;
use swarmjanitor::foldwalk::{add_candidates, TempRoots};
use swarmjanitor::lookread::{Judging, SessionPaths};
use swarmjanitor::run::Judge as _;
use swarmjanitor::types::Verdict;

const DAY: i64 = 86_400_000;

fn fresh(t: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sj-guards-{t}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn text(p: &std::path::Path) -> &str {
    p.to_str().unwrap()
}

/// A judge of a low disk, `days` after now.
fn judging(
    b: &std::path::Path,
    config: Option<&str>,
    state: Option<PathBuf>,
    days: i64,
) -> Judging {
    let uid = fs::metadata(b).unwrap().uid();
    let mut j = Judging::new(
        SessionPaths::under(text(&b.join("home"))),
        config.map(String::from),
        uid,
        state,
    )
    .with_boot_ms(0)
    .with_low_space(true)
    .with_clock_ahead_ms(days * DAY)
    .with_no_processes();
    j.begin();
    j
}

fn goes(j: &mut Judging, p: &std::path::Path, rule: &str) -> bool {
    matches!(j.ask_rule(text(p), Some(rule)).0, Verdict::Remove(_))
}

#[test]
fn a_scratch_group_folder_is_never_listed_or_removed() {
    let b = fresh("group");
    let uid = fs::metadata(&b).unwrap().uid();
    let scratch = b.join("scratch");
    let group = scratch.join("-Users-x-proj");
    let empty = scratch.join("s");
    fs::create_dir_all(group.join("one/scratchpad")).unwrap();
    fs::create_dir_all(&empty).unwrap();
    let mut set = CandSet::default();
    let mut t = TempRoots {
        user_temp: None,
        shared_temp: None,
        backstop: vec![text(&scratch).into()],
        scratch_root: Some(text(&scratch).into()),
        uid,
        skip: vec![],
        user_temp_ok: |_| true,
        shared_temp_ok: |_| true,
        next: 0,
    };
    add_candidates(&mut t, &mut set);
    set.finish();
    assert_eq!(set.len(), 0);
    let mut j = judging(&b, None, None, 30).with_scratch_root(text(&scratch));
    for p in [&group, &empty, &scratch, &b] {
        assert!(!goes(&mut j, p, "no-rule-folder"), "{p:?}");
    }
    let _ = fs::remove_dir_all(&b);
}

#[test]
fn a_folder_that_holds_another_backstop_root_is_not_listed() {
    let b = fresh("holds");
    let uid = fs::metadata(&b).unwrap().uid();
    fs::create_dir_all(b.join("code/outer/inner")).unwrap();
    fs::create_dir_all(b.join("code/spare")).unwrap();
    let mut set = CandSet::default();
    let mut t = TempRoots {
        user_temp: None,
        shared_temp: None,
        backstop: vec![
            text(&b.join("code")).into(),
            text(&b.join("code/outer/inner")).into(),
        ],
        scratch_root: None,
        uid,
        skip: vec![],
        user_temp_ok: |_| true,
        shared_temp_ok: |_| true,
        next: 0,
    };
    add_candidates(&mut t, &mut set);
    set.finish();
    assert!(!set.contains(text(&b.join("code/outer"))));
    assert!(set.contains(text(&b.join("code/spare"))));
    let _ = fs::remove_dir_all(&b);
}

#[test]
fn a_folder_that_holds_a_plain_copy_is_kept() {
    let b = fresh("plain");
    let copy = b.join("outer/copy");
    fs::create_dir_all(&copy).unwrap();
    let mut j = judging(&b, None, None, 30);
    j.note_plain(std::rc::Rc::new(
        swarmjanitor::plainset::PlainSet::from_pairs(vec![(text(&copy).into(), "/none".into())]),
    ));
    for rule in ["no-rule-folder", "temp-entries", "private-tmp-folders"] {
        assert!(!goes(&mut j, &b.join("outer"), rule), "{rule}");
    }
    let _ = fs::remove_dir_all(&b);
}

#[test]
fn no_temp_rule_reaches_claudes_config_folder_or_what_holds_it() {
    let b = fresh("cfg");
    let config = b.join("outer/agentcfg");
    fs::create_dir_all(config.join("projects/-x")).unwrap();
    let mut j = judging(&b, Some(text(&config)), None, 30);
    for rule in [
        "temp-entries",
        "private-tmp-folders",
        "no-rule-folder",
        "session-scratch",
    ] {
        for p in [&config, &config.join("projects"), &b.join("outer")] {
            assert!(!goes(&mut j, p, rule), "{rule} {p:?}");
        }
    }
    let _ = fs::remove_dir_all(&b);
}

#[test]
fn a_test_folder_with_a_git_copy_inside_is_kept() {
    let b = fresh("tf");
    let checkout = b.join("999999999-run");
    fs::create_dir_all(checkout.join("repo/.git")).unwrap();
    let bare = b.join("999999998-run");
    for part in ["r.git/objects", "r.git/refs"] {
        fs::create_dir_all(bare.join(part)).unwrap();
    }
    fs::write(bare.join("r.git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let state = b.join("state");
    fs::create_dir_all(&state).unwrap();
    let rules = format!(
        r#"{{"test-folders":{{"marks":{{"testDirs":"{}"}}}}}}"#,
        text(&b)
    );
    fs::write(state.join("rules.json"), rules).unwrap();
    let mut j = judging(&b, None, Some(state), 30).with_extras();
    let found = j.find_extra();
    for p in [&checkout, &bare] {
        assert!(found.iter().any(|(f, _)| f == text(p)), "{found:?}");
        assert!(!goes(&mut j, p, "test-folders"), "{p:?}");
    }
    let _ = fs::remove_dir_all(&b);
}

#[test]
fn loose_lock_and_pid_files_are_kept() {
    let b = fresh("lock");
    let mut j = judging(&b, None, None, 30);
    for name in ["mysql.sock.lock", "server.pid"] {
        fs::write(b.join(name), "1").unwrap();
    }
    let mut j2 = judging(&b, None, None, 30);
    for name in ["mysql.sock.lock", "server.pid"] {
        for rule in ["private-tmp-folders", "temp-entries"] {
            assert!(!goes(&mut j2, &b.join(name), rule), "{rule} {name}");
        }
    }
    fs::write(b.join("notes.txt"), "1").unwrap();
    assert!(goes(&mut j, &b.join("notes.txt"), "private-tmp-folders"));
    let _ = fs::remove_dir_all(&b);
}

#[test]
fn idle_days_set_on_the_temp_rules_hold_for_everything_in_their_folders() {
    let b = fresh("days");
    let scratch = b.join("scratch");
    let entry = b.join("entry");
    let loose = scratch.join("-Users-x/loose");
    let state = b.join("state");
    for d in [&entry, &loose, &state] {
        fs::create_dir_all(d).unwrap();
    }
    let rules = r#"{"temp-entries":{"marks":{"idleDays":7}},"private-tmp-folders":{"marks":{"idleDays":7}},"session-scratch":{"marks":{"idleDays":7}}}"#;
    let cases = [
        (&entry, "no-rule-folder"),
        (&entry, "temp-entries"),
        (&entry, "private-tmp-folders"),
        (&loose, "session-scratch"),
    ];
    for (days, want) in [(2, false), (8, true)] {
        fs::write(state.join("rules.json"), rules).unwrap();
        let mut j = judging(&b, None, Some(state.clone()), days).with_scratch_root(text(&scratch));
        for (p, rule) in cases {
            assert_eq!(goes(&mut j, p, rule), want, "{days} days {rule}");
        }
    }
    // With nothing set, the same folders go after two days on a low disk.
    let mut j = judging(&b, None, None, 2).with_scratch_root(text(&scratch));
    for (p, rule) in cases {
        assert!(goes(&mut j, p, rule), "unset {rule}");
    }
    let _ = fs::remove_dir_all(&b);
}
