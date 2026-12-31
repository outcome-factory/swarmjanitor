//! A random comparison of a walk that skips work (`src/index.rs`) against a full walk, over a tree that changes at
//! random: a new repository, a copied repository, each kind of unsaved work, a restart and a lost event history, with the
//! clock moving on between walks. A removal the index lets through that the full walk would not make fails the test.
//! The seeds are fixed, so a failure names the seed and the step that repeat it. `SJ_RANDOM_SEEDS=<n>` runs more seeds.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;
use swarmjanitor::events::Dirty;
use swarmjanitor::index::{Indexed, INDEX_FILE};
use swarmjanitor::lookread::{Judging, SessionPaths};
use swarmjanitor::run::Judge;
use swarmjanitor::types::Verdict;

const HOUR: i64 = 60 * 60 * 1000;
const STEPS: usize = 28;
const SEEDS: u64 = 6;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn git(dir: &Path, args: &[&str]) {
    let done = Command::new("git")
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
        .output()
        .unwrap();
    assert!(done.status.success(), "git {args:?}: {done:?}");
}

fn judging(base: &Path, ahead: i64) -> Judging {
    Judging::new(
        SessionPaths::under(base.join("home").to_str().unwrap()),
        None,
        swarmjanitor::current_uid(),
        Some(base.join("settings")),
    )
    .with_no_processes()
    .with_boot_ms(1)
    .with_clock_ahead_ms(ahead)
}

fn candidates(base: &Path) -> Vec<(String, Option<&'static str>)> {
    let mut names: Vec<String> = fs::read_dir(base.join("root"))
        .unwrap()
        .map(|e| e.unwrap().path().to_str().unwrap().to_string())
        .collect();
    names.sort();
    names
        .into_iter()
        .flat_map(|p| [None, Some("no-rule-folder"), Some("temp-entries")].map(|r| (p.clone(), r)))
        .collect()
}

fn walk(j: &mut dyn Judge, base: &Path) -> Vec<(String, Option<&'static str>, Verdict)> {
    j.begin();
    let out = candidates(base)
        .into_iter()
        .map(|(p, r)| {
            let v = j.ask_rule(&p, r).0;
            (p, r, v)
        })
        .collect();
    j.end();
    out
}

fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn repos(root: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join(".git").exists())
        .collect();
    v.sort();
    v
}

/// What the stream would say of the folders changed since the last walk.
#[derive(Default)]
struct Pending {
    folders: Vec<String>,
}

impl Pending {
    fn name(&mut self, p: &Path) {
        self.folders.push(p.to_str().unwrap().to_string());
    }
}

/// One random change; names the folder it touched.
fn change(rng: &mut Rng, root: &Path, n: usize, pending: &mut Pending) -> String {
    let all = repos(root);
    let pick = |rng: &mut Rng| all[rng.below(all.len())].clone();
    let kind = if all.is_empty() { 0 } else { rng.below(11) };
    match kind {
        0 => {
            let r = root.join(format!("new{n}"));
            put(&r.join("f"), "x");
            git(&r, &["init", "-q"]);
            pending.name(&r);
            pending.name(root);
            format!("new repository new{n}")
        }
        1 => {
            let from = pick(rng);
            let to = root.join(format!("copy{n}"));
            let done = Command::new("cp").arg("-R").arg(&from).arg(&to).status();
            assert!(done.unwrap().success());
            pending.name(&to);
            pending.name(root);
            format!("copied repository {}", to.display())
        }
        2 => {
            let r = pick(rng);
            put(&r.join(format!("untracked{n}")), "u");
            pending.name(&r);
            "untracked file".to_string()
        }
        3 => {
            let r = pick(rng);
            put(&r.join("f"), &format!("edit {n}"));
            pending.name(&r);
            "edited file".to_string()
        }
        4 => {
            let r = pick(rng);
            put(&r.join(format!("staged{n}")), "s");
            git(&r, &["add", &format!("staged{n}")]);
            pending.name(&r);
            "staged file".to_string()
        }
        5 => {
            let r = pick(rng);
            git(&r, &["add", "-A"]);
            git(&r, &["commit", "-qm", "c", "--allow-empty"]);
            pending.name(&r);
            pending.name(&r.join(".git"));
            "a commit".to_string()
        }
        6 => {
            let r = pick(rng);
            put(&r.join("f"), &format!("stash {n}"));
            let _ = Command::new("git")
                .arg("-C")
                .arg(&r)
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.invalid",
                    "-c",
                    "core.hooksPath=/dev/null",
                ])
                .args(["stash"])
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output();
            pending.name(&r);
            pending.name(&r.join(".git"));
            "stashed work".to_string()
        }
        7 => {
            let r = pick(rng);
            let _ = fs::remove_file(r.join("f"));
            pending.name(&r);
            "removed file".to_string()
        }
        8 => {
            let r = pick(rng);
            git(&r, &["checkout", "-q", "-b", &format!("work{n}")]);
            put(&r.join(format!("w{n}")), "w");
            git(&r, &["add", &format!("w{n}")]);
            git(&r, &["commit", "-qm", "w"]);
            pending.name(&r);
            pending.name(&r.join(".git"));
            "a commit on a new branch".to_string()
        }
        9 => {
            let d = root.join(format!("plain{n}"));
            put(&d.join("f"), "p");
            pending.name(&d);
            pending.name(root);
            "plain folder".to_string()
        }
        _ => {
            let all: Vec<PathBuf> = fs::read_dir(root)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            let d = &all[rng.below(all.len())];
            let _ = fs::remove_dir_all(d);
            pending.name(d);
            pending.name(root);
            "removed folder".to_string()
        }
    }
}

fn run_seed(seed: u64) -> (usize, usize) {
    let base = fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("sj-random-{seed}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    for d in ["home", "settings", "root"] {
        fs::create_dir_all(base.join(d)).unwrap();
    }
    let root = base.join("root");
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut pending = Pending::default();
    let mut ahead = 0i64;
    let (mut removals, mut missed) = (0, 0);
    let mut names = Vec::new();
    for step in 0..STEPS {
        // One to three changes between two walks.
        let mut did = Vec::new();
        for k in 0..=rng.below(3) {
            did.push(change(&mut rng, &root, step * 4 + k, &mut pending));
        }
        // The clock moves on by hours, and now and then by weeks.
        ahead += match rng.below(6) {
            0 => 0,
            1..=3 => HOUR * (1 + rng.below(30) as i64),
            _ => HOUR * 24 * (3 + rng.below(12) as i64),
        };
        let mode = rng.below(6);
        let why = format!("seed {seed} step {step} mode {mode} after {did:?} at +{ahead}ms");
        let full = walk(&mut judging(&base, ahead), &base);
        let mut indexed = Indexed::new(
            judging(&base, ahead),
            base.join("settings").join(INDEX_FILE),
        );
        let mut dirty = Dirty::default();
        match mode {
            // A restart: the history names what changed while the engine was off.
            0 => {
                dirty.replayed = true;
                dirty.folders = std::mem::take(&mut pending.folders);
            }
            // Lost event history: nothing is named and the places are lost.
            1 => {
                dirty.lost = vec![root.to_str().unwrap().to_string()];
                dirty.rescan = true;
                pending.folders.clear();
            }
            // A restart whose history could not be read.
            2 => {
                dirty.replayed = true;
                dirty.lost = vec![root.to_str().unwrap().to_string()];
                dirty.rescan = true;
                pending.folders.clear();
            }
            _ => dirty.folders = std::mem::take(&mut pending.folders),
        }
        dirty.folders.sort();
        dirty.folders.dedup();
        indexed.note_events(&dirty);
        let got = walk(&mut indexed, &base);
        // The tree can change between the two walks only by the clock, so the lists name the same folders.
        let was: HashSet<_> = full.iter().map(|(p, r, _)| (p.clone(), *r)).collect();
        for (p, r, v) in &got {
            assert!(was.contains(&(p.clone(), *r)), "{why}");
            let f = full.iter().find(|(fp, fr, _)| fp == p && fr == r).unwrap();
            if matches!(v, Verdict::Remove(_)) {
                removals += 1;
                assert!(
                    matches!(f.2, Verdict::Remove(_)),
                    "removed {p} ({r:?}) where a full walk keeps it ({:?}): {why}",
                    f.2
                );
            } else if matches!(f.2, Verdict::Remove(_)) {
                missed += 1;
            }
        }
        names.push(why);
    }
    fs::remove_dir_all(&base).unwrap();
    (removals, missed)
}

#[cfg(target_os = "macos")]
#[test]
fn the_index_never_removes_what_a_full_walk_keeps_over_random_changes() {
    let seeds = std::env::var("SJ_RANDOM_SEEDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(SEEDS);
    let started = Instant::now();
    let (mut removals, mut missed) = (0, 0);
    for seed in 1..=seeds {
        let (r, m) = run_seed(seed);
        removals += r;
        missed += m;
    }
    eprintln!(
        "random walks: {seeds} seeds, {removals} removals checked, {missed} removals only the full walk made, {:.1} s",
        started.elapsed().as_secs_f64()
    );
    assert_eq!(missed, 0, "a removal the full walk makes was held back");
    assert!(removals > 0, "the random tree never reaches a removal");
    assert!(
        started.elapsed().as_secs() < 120,
        "the test takes over 2 minutes"
    );
}
