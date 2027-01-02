//! A full walk over many plain copies of a few repositories starts at most one git program for each repository or
//! copy whose answer is not kept, and a second walk over the same unchanged tree starts none. Real git on made-up
//! folders. One test, because the count of started programs is the process's own.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use swarmjanitor::index::{Indexed, INDEX_FILE};
use swarmjanitor::lookread::{Judging, SessionPaths};
use swarmjanitor::run::Judge;
use swarmjanitor::types::Verdict;

const DAY: i64 = 24 * 60 * 60 * 1000;
const REPOS: usize = 3;
const COPIES: usize = 12;

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new(if Path::new("/usr/bin/git").exists() {
        "/usr/bin/git"
    } else {
        "git"
    })
    .arg("-C")
    .arg(dir)
    .args([
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@example.invalid",
        "-c",
        "core.hooksPath=/dev/null",
    ])
    .args(args)
    .env("GIT_CONFIG_GLOBAL", "/dev/null")
    .env("GIT_CONFIG_NOSYSTEM", "1")
    .status()
    .unwrap()
    .success();
    assert!(ok, "git {args:?}");
}

fn judging(base: &Path) -> Judging {
    Judging::new(
        SessionPaths::under(base.join("home").to_str().unwrap()),
        None,
        swarmjanitor::current_uid(),
        Some(base.join("settings")),
    )
    .with_no_processes()
    .with_boot_ms(1)
    .with_clock_ahead_ms(30 * DAY)
}

fn walk(base: &Path, copies: &[(String, String)]) -> Vec<(String, Verdict)> {
    let mut j = Indexed::new(judging(base), base.join("settings").join(INDEX_FILE));
    j.begin();
    j.note_plain(std::rc::Rc::new(
        swarmjanitor::plainset::PlainSet::from_pairs(copies.to_vec()),
    ));
    let out = copies
        .iter()
        .map(|(c, _)| (c.clone(), j.ask_rule(c, Some("plain-copies")).0))
        .collect();
    j.end();
    out
}

#[test]
fn a_walk_over_many_copies_starts_a_program_for_a_repository_not_a_copy_and_a_repeat_starts_none() {
    let base = fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("sj-starts-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    for d in ["home", "settings", "copies"] {
        fs::create_dir_all(base.join(d)).unwrap();
    }
    let mut copies: Vec<(String, String)> = Vec::new();
    let mut changed = 0;
    for r in 0..REPOS {
        let repo: PathBuf = base.join(format!("repo{r}"));
        let bare = base.join(format!("remote{r}.git"));
        fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "-q", "--bare"]);
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        for c in 0..COPIES {
            fs::write(repo.join("a.txt"), format!("repo {r} commit {c}\n")).unwrap();
            git(&repo, &["add", "a.txt"]);
            git(&repo, &["commit", "-q", "-m", &format!("c{c}")]);
        }
        git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
        git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        for c in 0..COPIES {
            let copy = base.join(format!("copies/c{r}-{c}"));
            fs::create_dir_all(&copy).unwrap();
            // Half of each repository's copies hold a file no commit has.
            let unmatched = c % 2 == 1;
            changed += usize::from(unmatched);
            let body = if unmatched {
                format!("other {r} {c}\n")
            } else {
                format!("repo {r} commit {c}\n")
            };
            fs::write(copy.join("a.txt"), body).unwrap();
            copies.push((
                copy.to_str().unwrap().to_string(),
                repo.to_str().unwrap().to_string(),
            ));
        }
    }
    let before = swarmjanitor::report::programs_started();
    let first = walk(&base, &copies);
    let started = swarmjanitor::report::programs_started() - before;
    let removed: Vec<&String> = first
        .iter()
        .filter(|(_, v)| matches!(v, Verdict::Remove(_)))
        .map(|(p, _)| p)
        .collect();
    assert_eq!(removed.len(), copies.len() - changed, "{first:?}");
    assert!(
        started as usize <= REPOS + copies.len(),
        "a walk over {} copies of {REPOS} repositories started {started} programs",
        copies.len()
    );
    // The removed copies are gone; the kept ones stay, unchanged.
    for p in &removed {
        fs::remove_dir_all(p).unwrap();
    }
    let left: Vec<(String, String)> = copies
        .iter()
        .filter(|(p, _)| Path::new(p).exists())
        .cloned()
        .collect();
    assert_eq!(left.len(), changed);
    let before = swarmjanitor::report::programs_started();
    let again = walk(&base, &left);
    let second = swarmjanitor::report::programs_started() - before;
    assert!(
        again.iter().all(|(_, v)| matches!(v, Verdict::Keep(_))),
        "{again:?}"
    );
    assert_eq!(
        second, 0,
        "a second walk over the same tree started {second} programs"
    );
    let _ = fs::remove_dir_all(&base);
}
