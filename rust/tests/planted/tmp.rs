//! Planted pairs for the temp-folder rules and the two folder rules that go by a listed place: a finished folder that
//! the Rust judge removes, and a live one it keeps. Each test prints `planted-pass <rule>` after every assert.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use swarmjanitor::foldrules::{
    find_closed_ticket_folders, find_test_folders, judge_closed_ticket_folder, judge_test_folder,
};
use swarmjanitor::judge::Look;
use swarmjanitor::temprules::{judge_temp_entry, walk_entry, TempAge, TempEntry};
use swarmjanitor::types::{GitAnswer, OwnerAnswer, ProcRef, Verdict};

fn root(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sj-planted-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn plant(dir: &Path, name: &str) -> String {
    let p = dir.join(name);
    fs::create_dir_all(&p).unwrap();
    fs::write(p.join("f"), vec![b'x'; 4096]).unwrap();
    p.to_string_lossy().to_string()
}

fn look(open: Vec<String>, procs: Vec<ProcRef>) -> Look {
    Look {
        read: true,
        cwds: Some(Vec::new()),
        open_paths: Some(open),
        procs: Some(procs),
        ..Look::default()
    }
}

/// The finished entry (its session is over) goes; the live one (a process has a file open inside) stays.
fn temp_pair(rule: &str, tag: &str, listed: bool) {
    let dir = root(tag);
    let (done, live) = (plant(&dir, "run-done"), plant(&dir, "run-live"));
    let uid = fs::metadata(&dir).unwrap().uid();
    let r = dir.to_string_lossy().to_string();
    let entry = |n: &str| TempEntry {
        path: format!("{r}/{n}"),
        name: n.into(),
        listed,
        root_forms: vec![r.clone()],
    };
    let l = look(vec![format!("{live}/f")], Vec::new());
    let judge = |n: &str, p: &str| {
        let walk = walk_entry(p, i64::MAX, uid, &[]);
        judge_temp_entry(
            rule,
            &entry(n),
            &TempAge::Over,
            &walk,
            false,
            GitAnswer::NotARepo,
            &l,
        )
    };
    let (fin, kept) = (judge("run-done", &done), judge("run-live", &live));
    let _ = fs::remove_dir_all(&dir);
    assert!(
        matches!(&fin, Verdict::Remove(w) if w.contains(rule)),
        "{fin:?}"
    );
    assert!(kept.is_keep(), "{kept:?}");
    println!("planted-pass {rule}");
}

#[test]
fn the_planted_finished_temp_entry_goes_and_the_live_one_is_kept() {
    temp_pair("temp-entries", "tempentry", false);
}

#[test]
fn the_planted_finished_private_tmp_folder_goes_and_the_live_one_is_kept() {
    temp_pair("private-tmp-folders", "privtmp", true);
}

#[test]
fn the_planted_finished_listed_run_folder_goes_and_the_live_one_is_kept() {
    temp_pair("listed-run-folders", "listedrun", true);
}

#[test]
fn the_planted_folder_of_a_finished_test_run_goes_and_the_one_of_a_live_run_is_kept() {
    let dir = root("testfolders");
    let live_pid = std::process::id() as i32;
    let done = plant(&dir, "2147483000-done");
    let live = plant(&dir, &format!("{live_pid}-live"));
    let found = find_test_folders(&[dir.to_string_lossy().to_string()]);
    assert_eq!(found.len(), 2);
    let me = ProcRef {
        pid: live_pid,
        ppid: 1,
        uid: 1,
        command: "node --test".into(),
        started_ms: 0,
    };
    let l = Look {
        user_id: fs::metadata(&dir).unwrap().uid(),
        ..look(Vec::new(), vec![me])
    };
    let v = |p: &str| judge_test_folder(found.iter().find(|t| t.path == p).unwrap(), &l);
    let (fin, kept) = (v(&done), v(&live));
    let _ = fs::remove_dir_all(&dir);
    assert!(matches!(fin, Verdict::Remove(_)), "{fin:?}");
    assert!(kept.is_keep(), "{kept:?}");
    println!("planted-pass test-folders");
}

#[test]
fn the_planted_folder_of_a_closed_ticket_goes_and_the_one_of_an_open_ticket_is_kept() {
    let dir = root("closedticket");
    let (done, live) = (plant(&dir, "ticket-closed"), plant(&dir, "ticket-open"));
    let found = find_closed_ticket_folders(&[dir.to_string_lossy().to_string()]);
    assert_eq!(found, vec![done.clone(), live.clone()]);
    let l = look(Vec::new(), Vec::new());
    let over = OwnerAnswer::Over { who: String::new() };
    let mine = OwnerAnswer::Mine {
        who: "an open ticket".into(),
    };
    let fin = judge_closed_ticket_folder(&done, &over, GitAnswer::NotARepo, &l);
    let kept = judge_closed_ticket_folder(&live, &mine, GitAnswer::NotARepo, &l);
    let _ = fs::remove_dir_all(&dir);
    assert!(matches!(fin, Verdict::Remove(_)), "{fin:?}");
    assert!(kept.is_keep(), "{kept:?}");
    println!("planted-pass closed-ticket-folders");
}

fn git_in(dir: &Path, args: &[&str]) {
    let o = std::process::Command::new("git")
        .args([
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "user.name=t",
            "-c",
            "commit.gpgsign=false",
        ])
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git runs in the test");
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

/// A clone whose every commit a host branch holds.
fn plant_clone(dir: &Path, name: &str, unpushed: bool) -> String {
    let p = dir.join(name);
    fs::create_dir_all(&p).unwrap();
    git_in(&p, &["init", "-q", "-b", "main"]);
    fs::write(p.join("a.txt"), "a\n").unwrap();
    git_in(&p, &["add", "a.txt"]);
    git_in(&p, &["commit", "-q", "-m", "init"]);
    git_in(
        &p,
        &[
            "remote",
            "add",
            "origin",
            "https://example.test/acme/gadgets.git",
        ],
    );
    git_in(&p, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    if unpushed {
        fs::write(p.join("b.txt"), "b\n").unwrap();
        git_in(&p, &["add", "b.txt"]);
        git_in(&p, &["commit", "-q", "-m", "more"]);
    }
    p.to_string_lossy().to_string()
}

/// A lasting repository on this Mac with one commit on `main` and no remote, outside the scratch root.
fn plant_source(dir: &Path, name: &str) -> String {
    let p = dir.join("lasting").join(name);
    fs::create_dir_all(&p).unwrap();
    git_in(&p, &["init", "-q", "-b", "main"]);
    fs::write(p.join("a.txt"), "a\n").unwrap();
    git_in(&p, &["add", "a.txt"]);
    git_in(&p, &["commit", "-q", "-m", "init"]);
    p.to_string_lossy().to_string()
}

/// A clone of `source` made by git at `at`.
fn clone_of(source: &str, at: &Path) -> String {
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    let o = std::process::Command::new("git")
        .args(["clone", "-q", source])
        .arg(at)
        .output()
        .unwrap();
    assert!(o.status.success());
    at.to_string_lossy().to_string()
}

/// The finished clone (every commit on a branch of its source folder, quiet) goes; the clone whose source has lost its
/// branch since the fetch stays, though its tracking branch names the commit; so does one with a commit no host holds.
#[test]
fn the_planted_finished_clone_goes_and_the_one_with_an_unpushed_commit_is_kept() {
    let dir = root("tempclones");
    let scratch = dir.join("scratch");
    let held = plant_source(&dir, "held");
    let lost = plant_source(&dir, "lost");
    let done = clone_of(&held, &scratch.join("one").join("gadgets"));
    let live = clone_of(&lost, &scratch.join("two").join("gadgets"));
    git_in(Path::new(&lost), &["checkout", "-q", "--detach"]);
    git_in(Path::new(&lost), &["branch", "-q", "-D", "main"]);
    let unpushed = plant_clone(&scratch.join("three"), "gadgets", true);
    let uid = fs::metadata(&dir).unwrap().uid();
    let roots = vec![scratch.to_string_lossy().to_string()];
    let mut l = look(Vec::new(), Vec::new());
    l.user_id = uid;
    l.now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
        + 86_400_000;
    let found = swarmjanitor::clones::find_clones(&roots, uid);
    assert_eq!(found.len(), 3);
    let judge = |p: &str| {
        let c = found.iter().find(|c| c.path == p).expect("found");
        swarmjanitor::clones::judge_clone(c, &l, 0, &|f| {
            swarmjanitor::gitcli::GitCli::new(&f.path).clone_keep(f.lent, &f.roots)
        })
    };
    let (fin, kept, kept_two) = (judge(&done), judge(&live), judge(&unpushed));
    let _ = fs::remove_dir_all(&dir);
    assert!(
        matches!(&fin, Verdict::Remove(w) if w.contains("temp-clones")),
        "{fin:?}"
    );
    assert!(kept.is_keep(), "{kept:?}");
    assert!(kept_two.is_keep(), "{kept_two:?}");
    println!("planted-pass temp-clones");
}
