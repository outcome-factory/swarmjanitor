//! The walk under the low mark, and the folders it must be able to judge: a folder of many entries and levels is
//! searched whole for a `.git`, and a keep made with room is asked again once space is low.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use swarmjanitor::foldwalk::TempRoots;
use swarmjanitor::judge::{judge_with, Look};
use swarmjanitor::log::Log;
use swarmjanitor::lookread::{flagged_in, git_of_folder, Judging, SessionPaths};
use swarmjanitor::run::{run_with, walk_look_spec, WalkJob};
use swarmjanitor::temprules::{walk_entry, TempWalk};
use swarmjanitor::types::{Folder, GitAnswer, Item, OwnerAnswer, Verdict};

const DAY: i64 = 24 * 60 * 60_000;

fn fresh(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sj-low-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn text(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// A full look with nothing running, `later` after now.
fn look(of: &Path, later: i64, low: bool) -> Look {
    Look {
        read: true,
        now_ms: swarmjanitor::log::now_ms() + later,
        idle_days: 7,
        low_space: low,
        temp_roots: swarmjanitor::lookread::temp_places(),
        user_id: fs::metadata(of).unwrap().uid(),
        owners_readable: true,
        cwds: Some(vec![]),
        open_paths: Some(vec![]),
        procs: Some(vec![]),
        protected: Some(vec![]),
        scan_when_asked: true,
        ..Look::default()
    }
}

fn judged(path: &Path, look: &Look) -> Verdict {
    let folder = Folder {
        path: text(path).to_string(),
        ..Folder::default()
    };
    judge_with(
        &Item::Folder(folder, OwnerAnswer::NotMine, GitAnswer::Unknown),
        look,
    )
}

#[test]
fn a_folder_of_many_entries_and_levels_is_searched_whole_and_goes_after_a_day_while_space_is_low() {
    let d = fresh("big");
    let mut deep = d.clone();
    for level in 0..12 {
        deep = deep.join(format!("level-{level}"));
        fs::create_dir_all(deep.with_file_name(format!("side-{level}"))).unwrap();
        fs::create_dir_all(&deep).unwrap();
    }
    for n in 0..20_100 {
        fs::write(deep.join(n.to_string()), "").unwrap();
    }
    assert_eq!(git_of_folder(text(&d)), GitAnswer::NotARepo);
    assert!(flagged_in(text(&d)).is_empty());
    assert!(judged(&d, &look(&d, 2 * DAY, false)).is_keep());
    assert!(judged(&d, &look(&d, DAY / 2, true)).is_keep());
    let v = judged(&d, &look(&d, 2 * DAY, true));
    assert!(matches!(v, Verdict::Remove(_)), "{v:?}");
    fs::create_dir_all(deep.join(".git")).unwrap();
    assert_eq!(git_of_folder(text(&d)), GitAnswer::Unknown);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn outside_the_temp_folders_low_space_does_not_shorten_the_idle_days() {
    let d = fresh("outside");
    let (tmp, code) = (d.join("tmp"), d.join("code"));
    for f in [tmp.join("item"), code.join("item")] {
        fs::create_dir_all(f).unwrap();
    }
    // Only `tmp` is a temp folder under this look.
    let of = |low: bool| Look {
        temp_roots: vec![text(&tmp).to_string()],
        ..look(&d, 2 * DAY, low)
    };
    let gone = |v: Verdict| matches!(v, Verdict::Remove(_));
    assert!(gone(judged(&tmp.join("item"), &of(true))));
    assert!(judged(&tmp.join("item"), &of(false)).is_keep());
    assert!(judged(&code.join("item"), &of(true)).is_keep());
    // The temp folder itself is no item of one.
    assert!(judged(&tmp, &of(true)).is_keep());
    // Idle days the user set are never shortened.
    let set = Look {
        idle_set: true,
        ..of(true)
    };
    assert!(judged(&tmp.join("item"), &set).is_keep());
    // After the full idle days a folder goes wherever it sits.
    let old = Look {
        temp_roots: Vec::new(),
        ..look(&d, 8 * DAY, false)
    };
    assert!(gone(judged(&code.join("item"), &old)));
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn idle_days_set_in_rules_json_are_never_shortened_by_low_space() {
    let base = fresh("set");
    let uid = fs::metadata(&base).unwrap().uid();
    let item = base.join("item");
    fs::create_dir_all(&item).unwrap();
    let state = base.join("state");
    fs::create_dir_all(&state).unwrap();
    let ask = |rules: &str| {
        use swarmjanitor::run::Judge as _;
        fs::write(state.join("rules.json"), rules).unwrap();
        let mut j = Judging::new(
            SessionPaths::under(text(&base.join("home"))),
            None,
            uid,
            Some(state.clone()),
        )
        .with_boot_ms(0)
        .with_low_space(true)
        .with_clock_ahead_ms(2 * DAY)
        .with_no_processes();
        j.begin();
        j.ask_rule(text(&item), Some("private-tmp-folders")).0
    };
    let v = ask("{}");
    assert!(matches!(v, Verdict::Remove(_)), "{v:?}");
    assert!(ask(r#"{"private-tmp-folders":{"marks":{"idleDays":7}}}"#).is_keep());
    // A protected folder stays, whatever the rule: the one gate before every rule.
    let held = format!(r#"{{"protected":["{}"]}}"#, text(&item));
    for rule in [
        "playwright-browsers",
        "module-caches",
        "test-folders",
        "closed-ticket-folders",
        "finished-board-runs",
        "private-tmp-folders",
    ] {
        fs::write(state.join("rules.json"), &held).unwrap();
        use swarmjanitor::run::Judge as _;
        let mut j = Judging::new(
            SessionPaths::under(text(&base.join("home"))),
            None,
            uid,
            Some(state.clone()),
        )
        .with_no_processes();
        j.begin();
        let v = j.ask_rule(text(&item), Some(rule)).0;
        assert!(
            matches!(&v, Verdict::Keep(w) if w.contains("protected")),
            "{rule}: {v:?}"
        );
    }
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn a_bare_repository_stays_however_old_it_is() {
    let d = fresh("bare");
    let bare = d.join("copy.git");
    fs::create_dir_all(bare.join("objects")).unwrap();
    fs::create_dir_all(bare.join("refs")).unwrap();
    fs::write(bare.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    assert!(judged(&d, &look(&d, 30 * DAY, true)).is_keep());
    let uid = fs::metadata(&d).unwrap().uid();
    assert_eq!(
        walk_entry(text(&d), i64::MAX, uid, &[]),
        TempWalk::Free {
            is_dir: true,
            has_git: true
        }
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_command_line_with_the_short_path_of_a_temp_folder_keeps_it() {
    // Only a Mac's temp folder is a link (`/var/...` for `/private/var/...`).
    let d = fresh("named");
    let Some(short) = text(&d).strip_prefix("/private") else {
        return;
    };
    let mut l = look(&d, 30 * DAY, true);
    l.procs = Some(vec![swarmjanitor::types::ProcRef {
        pid: 7,
        ppid: 1,
        uid: l.user_id,
        command: format!("serve --dir {short}"),
        started_ms: 0,
    }]);
    assert_eq!(
        judged(&d, &l),
        Verdict::Keep("a live process names it".into())
    );
    let _ = fs::remove_dir_all(&d);
}

/// One walk over `base`, and how many folders its judge was asked about.
fn walk(base: &Path, low: bool) -> u64 {
    let state = base.join("state");
    let home = base.join("home");
    let uid = fs::metadata(base).unwrap().uid();
    let mut judging = Judging::new(
        SessionPaths::under(text(&home)),
        None,
        uid,
        Some(state.clone()),
    )
    .with_low_space(low)
    .with_no_processes();
    let (mut rest, mut level) = (|_: Duration| (), || None);
    let path = |p: &str| base.join(p).to_string_lossy().into_owned();
    let job = WalkJob {
        roots: vec![path("repos")],
        every_turns: 100,
        cache_file: Some(state.join("cache.json")),
        owns_cache: true,
        look: Some(walk_look_spec(&state)),
        rest: &mut rest,
        level: &mut level,
        events: None,
        judge: Some(&mut judging),
        transcripts: None,
        look_rules: None,
        ask: None,
        scratch_root: None,
        temp_roots: Some(TempRoots {
            scratch_root: None,
            user_temp: None,
            shared_temp: None,
            backstop: vec![path("code")],
            uid,
            skip: Vec::new(),
            user_temp_ok: |_| true,
            shared_temp_ok: |_| true,
            next: 0,
        }),
        top_names: None,
    };
    let mut log = Log::new(Vec::new());
    run_with(&mut log, Some(1), Duration::ZERO, Some(job));
    let out = String::from_utf8(log.into_inner()).unwrap();
    let line = out
        .lines()
        .find(|l| l.contains("\"event\":\"walk\""))
        .unwrap_or_default();
    let at = line.split("\"judged\":").nth(1).expect(line);
    at.split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn a_keep_made_with_room_is_asked_again_once_space_is_low() {
    let base = fresh("reuse");
    for d in ["state", "home", "code/young", "repos/r/.git"] {
        fs::create_dir_all(base.join(d)).unwrap();
    }
    fs::write(base.join("state/cache.json"), "{\"format\":4}\n").unwrap();
    assert_eq!(walk(&base, false), 1);
    assert_eq!(walk(&base, false), 0, "a keep with room is held");
    assert_eq!(walk(&base, true), 1, "low space asks it again");
    assert_eq!(walk(&base, true), 0, "a keep found while low is held");
    assert_eq!(walk(&base, false), 0, "and holds with room too");
    let _ = fs::remove_dir_all(&base);
}
