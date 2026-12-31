//! Packages and build output that a tool can make again, at any depth of a linked worktree or a separate clone: the
//! finder over a made-up layout, and one test for each reason the judge keeps the folder. No git program runs: what
//! only git can say is given as `GitFacts`. The reasons are the Node engine's (test/rules-deep-folders.test.mjs).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use swarmjanitor::deepfolders::CACHEDIR_SIGNATURE;
use swarmjanitor::judge::Look;
use swarmjanitor::repofolders::*;
use swarmjanitor::types::{ProcRef, Verdict};

struct World {
    root: PathBuf,
    home: String,
    clone: String,
    registry: String,
}

/// A registered repository the app works in, and beside it a separate clone found under a repo root.
fn world(tag: &str) -> World {
    let root = std::env::temp_dir().join(format!("sj-deep-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    for name in ["code/app", "code2/clone"] {
        let repo = root.join(name);
        fs::create_dir_all(repo.join(".git/refs/remotes/origin")).unwrap();
        fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    }
    let registry = root.join("registry.json");
    fs::write(
        &registry,
        format!(
            r#"{{"schemaVersion":2,"worktrees":{{"a":{{"baseRepo":"{}/code/app","path":"{}/code/app/w"}}}}}}"#,
            root.display(),
            root.display()
        ),
    )
    .unwrap();
    World {
        home: root.to_string_lossy().to_string(),
        clone: root.join("code2/clone").to_string_lossy().to_string(),
        registry: registry.to_string_lossy().to_string(),
        root,
    }
}

fn old(p: &Path) {
    let t = SystemTime::now() - Duration::from_secs(3 * 86_400);
    fs::File::open(p).unwrap().set_modified(t).unwrap();
}

/// A package folder `rel` deep in the clone: a finished install, every file three days old.
fn package(w: &World, rel: &str) -> String {
    let nm = format!("{}/{rel}/node_modules", w.clone);
    fs::create_dir_all(format!("{nm}/pkg")).unwrap();
    fs::write(format!("{}/{rel}/package.json", w.clone), "{}").unwrap();
    fs::write(format!("{}/{rel}/package-lock.json", w.clone), "{}").unwrap();
    fs::write(format!("{nm}/pkg/index.js"), "x").unwrap();
    fs::write(format!("{nm}/.package-lock.json"), "{}").unwrap();
    for f in ["pkg/index.js", "pkg", ".package-lock.json", ""] {
        old(Path::new(&format!("{nm}/{f}")));
    }
    nm
}

fn look() -> Look {
    Look {
        read: true,
        // A day after every real file: the clone has been quiet.
        now_ms: 4_000_000_000_000,
        boot_ms: 0,
        idle_days: 7,
        low_space: true,
        owners_readable: true,
        cwds: Some(vec![]),
        open_paths: Some(vec![]),
        procs: Some(vec![]),
        ..Look::default()
    }
}

fn git() -> GitFacts {
    GitFacts {
        clean: Some(true),
        head_held: Some(true),
        ignored: Some(true),
        tracked: Some(false),
        files_committed: Some(true),
        pushed_commit: None,
    }
}

fn found(w: &World, kinds: &[&str]) -> Vec<Rebuildable> {
    let scan = scan_repos(
        &w.registry,
        Some(vec![format!("{}/code2", w.home)]),
        &w.home,
    );
    rebuildable_folders(&scan, &["node_modules"], kinds)
}

fn goes(v: &Verdict) -> bool {
    matches!(v, Verdict::Remove(_))
}

fn why(v: &Verdict) -> String {
    format!("{v:?}")
}

#[test]
fn a_package_folder_three_levels_deep_in_a_separate_clone_goes_and_the_unsaved_file_stays() {
    let w = world("go");
    package(&w, "apps/web/ui");
    fs::write(format!("{}/draft.txt", w.clone), "unsaved").unwrap();
    let all = found(&w, &["node_modules"]);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].deep.as_deref(), Some("node_modules"));
    assert!(goes(&judge_idle_node_modules(&all[0], &git(), &look())));
    assert!(Path::new(&format!("{}/draft.txt", w.clone)).exists());
    let _ = fs::remove_dir_all(&w.root);
}

#[test]
fn the_main_checkout_of_a_repository_the_app_works_in_is_read_for_deep_kinds_only() {
    let w = world("worked");
    let nm = format!("{}/code/app/a/node_modules", w.home);
    fs::create_dir_all(&nm).unwrap();
    fs::write(format!("{nm}/.package-lock.json"), "{}").unwrap();
    assert!(found(&w, &[]).is_empty());
    let all = found(&w, &["node_modules"]);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].deep.as_deref(), Some("node_modules"));
    let _ = fs::remove_dir_all(&w.root);
}

#[test]
fn a_folder_with_no_proof_is_not_found_even_when_git_ignores_it() {
    let w = world("noproof");
    for d in ["no-record/node_modules/pkg", "no-swift/.build", "plain/x"] {
        fs::create_dir_all(format!("{}/{d}", w.clone)).unwrap();
    }
    fs::write(
        format!("{}/plain/CACHEDIR.TAG", w.clone),
        "Signature: not-the-mark\n",
    )
    .unwrap();
    assert!(found(&w, &["node_modules", "swift", "cachedir"]).is_empty());
    let _ = fs::remove_dir_all(&w.root);
}

#[test]
fn space_not_low_and_a_checkout_changed_within_the_day_keep_it() {
    let w = world("time");
    package(&w, "a/b/c");
    let r = &found(&w, &["node_modules"])[0];
    let mut l = look();
    l.low_space = false;
    assert!(why(&judge_idle_node_modules(r, &git(), &l)).contains("space is not low"));
    // The clone's own files were written just now: with the clock at the real time, it is not quiet.
    let mut l = look();
    l.now_ms = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    assert!(why(&judge_idle_node_modules(r, &git(), &l)).contains("changed since the last restart"));
    let _ = fs::remove_dir_all(&w.root);
}

#[test]
fn git_facts_keep_a_tracked_unignored_or_uncommitted_folder() {
    let w = world("git");
    package(&w, "g/h");
    let r = &found(&w, &["node_modules"])[0];
    let mut g = git();
    g.ignored = Some(false);
    assert!(why(&judge_idle_node_modules(r, &g, &look())).contains("not ignored by git"));
    let mut g = git();
    g.tracked = Some(true);
    assert!(why(&judge_idle_node_modules(r, &g, &look())).contains("git tracks files in it"));
    let mut g = git();
    g.files_committed = Some(false);
    assert!(why(&judge_idle_node_modules(r, &g, &look())).contains("not committed and unchanged"));
    let mut g = git();
    g.files_committed = None;
    assert!(judge_idle_node_modules(r, &g, &look()).is_keep());
    let _ = fs::remove_dir_all(&w.root);
}

#[test]
fn a_file_changed_after_the_install_record_keeps_it_and_a_tool_cache_does_not_count() {
    let w = world("edit");
    let edited = package(&w, "e/edited");
    let cached = package(&w, "e/cached");
    fs::write(format!("{edited}/pkg/index.js"), "patched by hand").unwrap();
    fs::create_dir_all(format!("{cached}/.cache")).unwrap();
    fs::write(format!("{cached}/.cache/tool.json"), "{}").unwrap();
    let all = found(&w, &["node_modules"]);
    for r in &all {
        let v = judge_idle_node_modules(r, &git(), &look());
        if r.path == edited {
            assert!(
                why(&v).contains("changed after the install record"),
                "{v:?}"
            );
        } else {
            assert!(goes(&v), "{v:?}");
        }
    }
    let _ = fs::remove_dir_all(&w.root);
}

#[test]
fn a_folder_that_holds_a_git_repository_keeps_it() {
    let w = world("repo");
    let nm = package(&w, "r/s");
    fs::create_dir_all(format!("{nm}/vendored/.git")).unwrap();
    for f in ["vendored/.git", "vendored", ""] {
        old(Path::new(&format!("{nm}/{f}")));
    }
    let r = &found(&w, &["node_modules"])[0];
    assert!(why(&judge_idle_node_modules(r, &git(), &look())).contains("holds a git repository"));
    // The question before git reads no folder through, so it cannot see the repository; the other checks still keep.
    assert!(goes(&keeps_unread(r, &git(), &look(), true)));
    let mut g = git();
    g.ignored = Some(false);
    assert!(why(&keeps_unread(r, &g, &look(), true)).contains("not ignored by git"));
    let _ = fs::remove_dir_all(&w.root);
}

fn tagged(w: &World, rel: &str) -> String {
    let dir = format!("{}/{rel}", w.clone);
    fs::create_dir_all(format!("{dir}/x")).unwrap();
    fs::write(
        format!("{dir}/CACHEDIR.TAG"),
        format!("{CACHEDIR_SIGNATURE}\n# made by a tool\n"),
    )
    .unwrap();
    fs::write(format!("{dir}/x/o"), "x").unwrap();
    dir
}

#[test]
fn a_python_environment_is_kept_also_one_with_a_cache_mark_and_a_plain_cache_goes() {
    let w = world("py");
    let venv = tagged(&w, "a/venv");
    fs::write(format!("{venv}/pyvenv.cfg"), "home = /usr/bin\n").unwrap();
    let cache = tagged(&w, "a/out-cache");
    for r in &found(&w, &["cachedir"]) {
        let v = judge_rebuildable_folder(r, &git(), &look());
        if r.path == venv {
            assert!(why(&v).contains("a Python environment"), "{v:?}");
        } else {
            assert_eq!(r.path, cache);
            assert!(goes(&v), "{v:?}");
        }
    }
    let _ = fs::remove_dir_all(&w.root);
}

#[test]
fn a_swift_build_folder_goes_with_its_package_file_committed() {
    let w = world("swift");
    fs::create_dir_all(format!("{}/s/ok/.build/x", w.clone)).unwrap();
    fs::write(format!("{}/s/ok/Package.swift", w.clone), "//").unwrap();
    fs::write(format!("{}/s/ok/.build/x/o", w.clone), "x").unwrap();
    let all = found(&w, &["swift"]);
    assert_eq!(all.len(), 1);
    assert!(goes(&judge_rebuildable_folder(&all[0], &git(), &look())));
    let mut g = git();
    g.files_committed = Some(false);
    assert!(judge_rebuildable_folder(&all[0], &g, &look()).is_keep());
    let _ = fs::remove_dir_all(&w.root);
}

#[test]
fn a_process_in_the_checkout_one_running_a_program_from_it_or_a_setting_that_names_it_keeps_it() {
    let w = world("use");
    package(&w, "p/q");
    let r = &found(&w, &["node_modules"])[0];
    let mut l = look();
    l.cwds = Some(vec![w.clone.clone()]);
    assert!(why(&judge_idle_node_modules(r, &git(), &l)).contains("in use"));
    let mut l = look();
    l.procs = Some(vec![ProcRef {
        pid: 4242,
        ppid: 1,
        uid: 501,
        command: format!("{}/p/q/node_modules/.bin/serve", w.clone),
        started_ms: 0,
    }]);
    assert!(why(&judge_idle_node_modules(r, &git(), &l)).contains("in use"));
    let mut l = look();
    l.procs = None;
    assert!(judge_idle_node_modules(r, &git(), &l).is_keep());
    fs::create_dir_all(format!("{}/Library/LaunchAgents", w.home)).unwrap();
    fs::write(
        format!("{}/Library/LaunchAgents/job.plist", w.home),
        format!("<string>{}/p/q/run.sh</string>", w.clone),
    )
    .unwrap();
    let mut l = look();
    l.home = Some(w.home.clone());
    assert!(why(&judge_idle_node_modules(r, &git(), &l)).contains("setting names the checkout"));
    let _ = fs::remove_dir_all(&w.root);
}

#[test]
fn each_deep_folder_belongs_to_one_rule_only() {
    let w = world("one");
    let nm = package(&w, "o/npm");
    let cache = tagged(&w, "tagged");
    fs::create_dir_all(format!("{}/o/sw/.build", w.clone)).unwrap();
    fs::write(format!("{}/o/sw/Package.swift", w.clone), "//").unwrap();
    let a: Vec<String> = found(&w, &["node_modules"])
        .into_iter()
        .map(|r| r.path)
        .collect();
    let mut b: Vec<String> = found(&w, &["swift", "cachedir"])
        .into_iter()
        .map(|r| r.path)
        .collect();
    b.sort();
    let mut want = vec![format!("{}/o/sw/.build", w.clone), cache];
    want.sort();
    assert_eq!(a, vec![nm]);
    assert_eq!(b, want);
    let _ = fs::remove_dir_all(&w.root);
}

#[test]
fn a_cache_or_swift_build_written_in_the_last_10_minutes_keeps_it() {
    let w = world("recent");
    let tag = format!("{}/a/cache", w.clone);
    fs::create_dir_all(&tag).unwrap();
    fs::write(format!("{tag}/CACHEDIR.TAG"), CACHEDIR_SIGNATURE).unwrap();
    let swift = format!("{}/b", w.clone);
    fs::create_dir_all(format!("{swift}/.build")).unwrap();
    fs::write(format!("{swift}/Package.swift"), "").unwrap();
    let all = found(&w, &["cachedir", "swift"]);
    assert_eq!(all.len(), 2, "{all:?}");
    let l = look();
    for r in &all {
        assert!(goes(&judge_rebuildable_folder(r, &git(), &l)), "{r:?}");
        // One file written a minute before the look.
        let f = format!("{}/out", r.path);
        fs::write(&f, "x").unwrap();
        fs::File::open(&f)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_millis(l.now_ms as u64 - 60_000))
            .unwrap();
        let v = judge_rebuildable_folder(r, &git(), &l);
        assert!(why(&v).contains("last 10 minutes"), "{v:?}");
        // Gone again, so the other folder is judged in a quiet checkout.
        fs::remove_file(&f).unwrap();
    }
    let _ = fs::remove_dir_all(&w.root);
}
