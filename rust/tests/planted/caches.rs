//! Planted pairs for six folder rules: one finished item the Rust judge removes and one live item it keeps. Each test
//! prints `planted-pass <rule>` only after both answers are right.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use swarmjanitor::foldrules::{
    find_module_caches, judge_chrome_copy, judge_finished_board_run, judge_module_cache,
    judge_playwright_build, judge_uv_entry, judge_vm_image, PlaywrightBuild, UvEntry,
};
use swarmjanitor::judge::Look;
use swarmjanitor::types::{GitAnswer, OwnerAnswer, ProcRef, Verdict};

fn root(tag: &str) -> PathBuf {
    let r = std::env::temp_dir().join(format!("sj-planted-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&r);
    fs::create_dir_all(&r).unwrap();
    r.canonicalize().unwrap()
}

fn quiet() -> Look {
    Look {
        read: true,
        low_space: true,
        cwds: Some(Vec::new()),
        open_paths: Some(Vec::new()),
        procs: Some(Vec::new()),
        ..Look::default()
    }
}

fn dir_with_file(p: &Path) -> String {
    fs::create_dir_all(p).unwrap();
    fs::write(p.join("f"), b"x").unwrap();
    p.to_string_lossy().to_string()
}

fn removed(v: &Verdict) -> bool {
    matches!(v, Verdict::Remove(_))
}

#[test]
fn the_planted_finished_board_run_goes_and_the_live_one_is_kept() {
    let r = root("board");
    let done = dir_with_file(&r.join("run-done"));
    let live = dir_with_file(&r.join("run-live"));
    let l = quiet();
    let over = OwnerAnswer::Over {
        who: "a finished run".into(),
    };
    let mine = OwnerAnswer::Mine {
        who: "a live run".into(),
    };
    let a = judge_finished_board_run(&done, &over, GitAnswer::NotARepo, &l);
    let b = judge_finished_board_run(&live, &mine, GitAnswer::NotARepo, &l);
    let _ = fs::remove_dir_all(&r);
    assert!(removed(&a), "{a:?}");
    assert!(b.is_keep(), "{b:?}");
    println!("planted-pass finished-board-runs");
}

#[test]
fn the_planted_unused_module_cache_goes_and_the_one_a_repository_links_is_kept() {
    let r = root("modcache");
    let listed = r.join("listed");
    let repo = r.join("repo");
    fs::create_dir_all(&listed).unwrap();
    fs::create_dir_all(&repo).unwrap();
    fs::write(repo.join("package-lock.json"), b"{\"lock\":1}").unwrap();
    let mk = |n: &str| {
        let p = listed.join(n);
        fs::create_dir_all(p.join("node_modules/pkg")).unwrap();
        fs::write(p.join("node_modules/pkg/index.js"), b"x").unwrap();
        p.to_string_lossy().to_string()
    };
    let gone = mk("dddddddd33333333");
    let linked = mk("abcdef0123456789");
    std::os::unix::fs::symlink(format!("{linked}/node_modules"), repo.join("node_modules"))
        .unwrap();
    let all = find_module_caches(
        &[listed.to_string_lossy().to_string()],
        &[repo.to_string_lossy().to_string()],
    );
    let l = quiet();
    let v = |p: &str| judge_module_cache(all.iter().find(|c| c.path == p).unwrap(), &l);
    let (a, b) = (v(&gone), v(&linked));
    let _ = fs::remove_dir_all(&r);
    assert!(removed(&a), "{a:?}");
    assert!(b.is_keep(), "{b:?}");
    println!("planted-pass module-caches");
}

#[test]
fn the_planted_idle_vm_image_goes_and_the_one_a_process_holds_open_is_kept() {
    let r = root("vm");
    let done = dir_with_file(&r.join("a/claudevm.bundle"));
    let live = dir_with_file(&r.join("b/claudevm.bundle"));
    let mut l = quiet();
    l.open_paths = Some(vec![format!("{live}/f")]);
    let (a, b) = (judge_vm_image(&done, &l), judge_vm_image(&live, &l));
    let _ = fs::remove_dir_all(&r);
    assert!(removed(&a), "{a:?}");
    assert!(b.is_keep(), "{b:?}");
    println!("planted-pass claude-vm-images");
}

#[test]
fn the_planted_old_uv_entry_goes_and_the_one_a_process_names_through_a_link_is_kept() {
    let r = root("uv");
    let done = dir_with_file(&r.join("archive-v0/old"));
    let live = dir_with_file(&r.join("archive-v0/used"));
    let link = r.join("environments-v2/env").to_string_lossy().to_string();
    let mut l = quiet();
    l.now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
        + 3 * 86_400_000;
    l.procs = Some(vec![ProcRef {
        pid: 1,
        ppid: 0,
        uid: 0,
        command: format!("{link}/bin/python run.py"),
        started_ms: 1,
    }]);
    let a = judge_uv_entry(
        &UvEntry {
            path: done,
            links: Vec::new(),
        },
        &l,
    );
    let b = judge_uv_entry(
        &UvEntry {
            path: live,
            links: vec![link],
        },
        &l,
    );
    let _ = fs::remove_dir_all(&r);
    assert!(removed(&a), "{a:?}");
    assert!(b.is_keep(), "{b:?}");
    println!("planted-pass uv-cache-entries");
}

#[test]
fn the_planted_chrome_copy_with_no_older_chrome_goes_and_the_one_with_a_file_open_is_kept() {
    let r = root("chrome");
    let done = dir_with_file(&r.join("code_sign_clone.aaaa"));
    let live = dir_with_file(&r.join("code_sign_clone.bbbb"));
    let mut l = quiet();
    l.open_paths = Some(vec![format!("{live}/f")]);
    let (a, b) = (judge_chrome_copy(&done, &l), judge_chrome_copy(&live, &l));
    let _ = fs::remove_dir_all(&r);
    assert!(removed(&a), "{a:?}");
    assert!(b.is_keep(), "{b:?}");
    println!("planted-pass chrome-copies");
}

#[test]
fn the_planted_unneeded_browser_build_goes_and_the_needed_one_is_kept() {
    let r = root("pw");
    let old = dir_with_file(&r.join("chromium-1001"));
    let cur = dir_with_file(&r.join("chromium-1002"));
    let needed: BTreeSet<String> = ["chromium-1002".to_string()].into();
    let build = |path: &str, name: &str| PlaywrightBuild {
        path: path.to_string(),
        name: name.to_string(),
        needed: needed.clone(),
    };
    let l = quiet();
    let a = judge_playwright_build(&build(&old, "chromium-1001"), &l);
    let b = judge_playwright_build(&build(&cur, "chromium-1002"), &l);
    let _ = fs::remove_dir_all(&r);
    assert!(removed(&a), "{a:?}");
    assert!(b.is_keep(), "{b:?}");
    println!("planted-pass playwright-browsers");
}
