//! Planted pairs for the five repository folder rules: a finished folder (its session is over, or it is idle and
//! clean) that the judge removes, and a live one (a session owns it, or a process works in it) that it keeps.

use std::fs;
use std::path::PathBuf;

use swarmjanitor::judge::Look;
use swarmjanitor::repofolders::*;
use swarmjanitor::types::{GitAnswer, OwnerAnswer, Verdict};

struct World {
    root: PathBuf,
    home: String,
    repo: String,
    wt: String,
    registry: String,
}

fn world(tag: &str) -> World {
    let root = std::env::temp_dir().join(format!("sj-planted-repo-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let repo = root.join("code/app");
    let admin = repo.join(".git/worktrees/w1");
    let wt = repo.join(".claude/worktrees/w1");
    fs::create_dir_all(&admin).unwrap();
    fs::create_dir_all(repo.join(".git/refs/remotes/origin")).unwrap();
    fs::create_dir_all(&wt).unwrap();
    fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(
        repo.join(".git/refs/remotes/origin/HEAD"),
        "ref: refs/remotes/origin/trunk\n",
    )
    .unwrap();
    fs::write(admin.join("HEAD"), "ref: refs/heads/feature\n").unwrap();
    fs::write(admin.join("gitdir"), format!("{}/.git\n", wt.display())).unwrap();
    fs::write(wt.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();
    let registry = root.join("registry.json");
    fs::write(
        &registry,
        format!(
            r#"{{"schemaVersion":2,"worktrees":{{"a":{{"baseRepo":"{}","path":"{}"}}}}}}"#,
            repo.display(),
            wt.display()
        ),
    )
    .unwrap();
    World {
        home: root.to_string_lossy().to_string(),
        repo: repo.to_string_lossy().to_string(),
        wt: wt.to_string_lossy().to_string(),
        registry: registry.to_string_lossy().to_string(),
        root,
    }
}

fn look() -> Look {
    Look {
        read: true,
        now_ms: 4_000_000_000_000,
        boot_ms: 0,
        idle_days: 7,
        owners_readable: true,
        cwds: Some(vec![]),
        open_paths: Some(vec![]),
        procs: Some(vec![]),
        ..Look::default()
    }
}

/// The same look with a process working inside `dir`.
fn busy(dir: &str) -> Look {
    Look {
        cwds: Some(vec![dir.to_string()]),
        ..look()
    }
}

fn over() -> OwnerAnswer {
    OwnerAnswer::Over { who: "s".into() }
}

fn mine() -> OwnerAnswer {
    OwnerAnswer::Mine { who: "s".into() }
}

fn clean() -> GitFacts {
    GitFacts {
        clean: Some(true),
        head_held: Some(true),
        ignored: Some(true),
        tracked: Some(false),
        files_committed: Some(true),
        pushed_commit: Some("0123456789abcdef".into()),
    }
}

fn goes(v: &Verdict) -> bool {
    matches!(v, Verdict::Remove(_))
}

#[test]
fn the_planted_finished_worktree_goes_and_the_one_of_a_live_session_is_kept() {
    let w = world("wt");
    let scan = scan_repos(&w.registry, Some(vec![]), &w.home);
    let c = linked_copies(&scan, false).remove(0);
    let done = judge_worktree(&c, &over(), &clean(), &look());
    let live = judge_worktree(&c, &mine(), &clean(), &look());
    let busy_one = judge_worktree(&c, &over(), &clean(), &busy(&w.wt));
    let _ = fs::remove_dir_all(&w.root);
    assert!(goes(&done), "{done:?}");
    assert!(live.is_keep(), "{live:?}");
    assert!(busy_one.is_keep(), "{busy_one:?}");
    println!("planted-pass worktrees");
}

fn rebuildable(w: &World) -> Rebuildable {
    fs::create_dir_all(format!("{}/node_modules", w.wt)).unwrap();
    fs::write(format!("{}/package.json", w.wt), "{}").unwrap();
    fs::write(format!("{}/package-lock.json", w.wt), "{}").unwrap();
    let scan = scan_repos(&w.registry, Some(vec![]), &w.home);
    rebuildable_folders(&scan, &["node_modules"]).remove(0)
}

#[test]
fn the_planted_finished_rebuildable_folder_goes_and_the_one_a_process_works_in_is_kept() {
    let w = world("rb");
    let r = rebuildable(&w);
    // The checkout changed just now, so it is not idle: git's facts decide, and it is clean and owned.
    let fresh = Look {
        now_ms: 0,
        ..look()
    };
    let fresh_busy = Look {
        now_ms: 0,
        ..busy(&w.wt)
    };
    let done = judge_rebuildable_folder(&r, &clean(), &fresh);
    let live = judge_rebuildable_folder(&r, &clean(), &fresh_busy);
    let _ = fs::remove_dir_all(&w.root);
    assert!(goes(&done), "{done:?}");
    assert!(live.is_keep(), "{live:?}");
    println!("planted-pass rebuildable-folders");
}

#[test]
fn the_planted_idle_node_modules_goes_and_the_one_a_process_works_in_is_kept() {
    let w = world("nm");
    let r = rebuildable(&w);
    let done = judge_idle_node_modules(&r, &clean(), &look());
    let live = judge_idle_node_modules(&r, &clean(), &busy(&w.wt));
    // A checkout that changed just now is not idle either.
    let fresh = judge_idle_node_modules(
        &r,
        &clean(),
        &Look {
            now_ms: 0,
            ..look()
        },
    );
    let _ = fs::remove_dir_all(&w.root);
    assert!(goes(&done), "{done:?}");
    assert!(live.is_keep(), "{live:?}");
    assert!(fresh.is_keep(), "{fresh:?}");
    println!("planted-pass idle-node-modules");
}

#[test]
fn the_planted_finished_scratch_folder_goes_and_the_one_of_a_live_session_is_kept() {
    let w = world("sc");
    let sc = w.root.join("scratch");
    fs::create_dir_all(sc.join("-Users-a-b/done1")).unwrap();
    fs::create_dir_all(sc.join("-Users-a-b/live1")).unwrap();
    let got = scratch_candidates(&sc.to_string_lossy());
    let by = |id: &str| got.iter().find(|s| s.id == id).unwrap();
    let done = judge_scratch(by("done1"), &over(), GitAnswer::NotARepo, &look());
    let live = judge_scratch(by("live1"), &mine(), GitAnswer::NotARepo, &look());
    let _ = fs::remove_dir_all(&w.root);
    assert!(goes(&done), "{done:?}");
    assert!(live.is_keep(), "{live:?}");
    println!("planted-pass session-scratch");
}

#[test]
fn the_planted_finished_plain_copy_goes_and_the_one_of_a_live_session_is_kept() {
    let w = world("pc");
    fs::create_dir_all(w.root.join("code/copy/src")).unwrap();
    fs::write(w.root.join("code/copy/README.md"), "x").unwrap();
    let scan = scan_repos(&w.registry, Some(vec![format!("{}/code", w.home)]), &w.home);
    let mut tops = |_: &str| Some(vec!["src".to_string(), "README.md".to_string()]);
    let found = plain_copies(&scan, &mut tops);
    assert_eq!(found.len(), 1);
    let done = judge_plain_copy(&found[0], &over(), &clean(), &look());
    let live = judge_plain_copy(&found[0], &mine(), &clean(), &look());
    let busy_one = judge_plain_copy(&found[0], &over(), &clean(), &busy(&found[0].path));
    let _ = fs::remove_dir_all(&w.root);
    assert!(goes(&done), "{done:?}");
    assert!(live.is_keep(), "{live:?}");
    assert!(busy_one.is_keep(), "{busy_one:?}");
    println!("planted-pass plain-copies");
}
