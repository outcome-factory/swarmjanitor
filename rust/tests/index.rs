//! The verdict index (`src/index.rs`): the judge behind it and the judge alone give the same answer for every folder
//! of a changing tree, and only keeps that no file change can lift are held.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use swarmjanitor::index::{Facts, Indexed, INDEX_FILE, MAX_HOLD_MS};
use swarmjanitor::lookread::{Judging, SessionPaths};
use swarmjanitor::run::Judge;
use swarmjanitor::types::Verdict;

const HOUR: i64 = 60 * 60 * 1000;
const DAY: i64 = 24 * HOUR;

fn scene(tag: &str) -> PathBuf {
    let base = fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("sj-index-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    for d in ["home", "settings", "root", "aside"] {
        fs::create_dir_all(base.join(d)).unwrap();
    }
    base
}

fn git(dir: &Path, args: &[&str]) {
    let done = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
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

/// The folders right inside `root`, each under the two rules that take any folder.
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

fn index(base: &Path, ahead: i64) -> Indexed<Judging> {
    Indexed::new(judging(base, ahead), base.join("settings").join(INDEX_FILE))
}

/// One walk of each at the clock `ahead`; a new judge each time, as after a restart. Gives what the index did.
fn same(base: &Path, ahead: i64, step: &str) -> swarmjanitor::index::Counts {
    let full = walk(&mut judging(base, ahead), base);
    let mut indexed = index(base, ahead);
    let got = walk(&mut indexed, base);
    assert_eq!(got, full, "{step}");
    indexed.counts
}

#[cfg(target_os = "macos")]
#[test]
fn the_indexed_walk_and_the_full_walk_agree_over_a_changing_tree() {
    let base = scene("same");
    let root = base.join("root");
    let put = |p: &str| {
        let p = root.join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "x").unwrap();
    };
    for f in ["plain/a/f", "deep/a/b/c/f", "moved/f", "com.example.app/f"] {
        put(f);
    }
    fs::create_dir_all(root.join("linked")).unwrap();
    std::os::unix::fs::symlink("/etc/hosts", root.join("linked/l")).unwrap();
    put("repo/f");
    git(&root.join("repo"), &["init", "-q"]);
    // A folder made now and never touched again, to take the place of one later.
    fs::create_dir_all(base.join("aside/older")).unwrap();

    let first = same(&base, 0, "first walk");
    assert_eq!(first.held, 0);
    let again = same(&base, 0, "nothing changed");
    assert!(again.held > 0, "{again:?}");

    put("plain/a/new");
    same(&base, 0, "a file is made");
    fs::remove_file(root.join("deep/a/b/c/f")).unwrap();
    same(&base, 0, "a file is removed deep down");
    fs::rename(root.join("moved"), root.join("renamed")).unwrap();
    same(&base, 0, "a folder is renamed");
    git(&root.join("repo"), &["add", "f"]);
    git(&root.join("repo"), &["commit", "-qm", "one"]);
    same(&base, 0, "a commit");
    put("repo/g");
    same(&base, 0, "uncommitted work");
    same(&base, HOUR, "an hour idle");
    // A walk that dies before it ends saves nothing: the next one reads the older file.
    let before = fs::read(base.join("settings").join(INDEX_FILE)).unwrap();
    put("plain/a/after-crash");
    let mut dies = index(&base, HOUR);
    dies.begin();
    for (p, r) in candidates(&base) {
        dies.ask_rule(&p, r);
    }
    drop(dies);
    assert_eq!(
        fs::read(base.join("settings").join(INDEX_FILE)).unwrap(),
        before
    );
    same(&base, HOUR, "after a walk that died");
    // Across the idle days in small steps: a line must be due the moment the full walk would answer otherwise.
    for hours in (6..=9 * 24).step_by(6) {
        same(
            &base,
            i64::from(hours) * HOUR,
            &format!("{hours} hours idle"),
        );
        if hours % 48 == 0 {
            put(&format!("plain/a/at-{hours}"));
        }
    }
    // Lines written an hour before the idle days run out must be due just after: nothing else can ask them again.
    fs::remove_file(base.join("settings").join(INDEX_FILE)).unwrap();
    same(&base, 7 * DAY - HOUR, "an hour before the idle days");
    let held = same(&base, 7 * DAY - HOUR / 2, "half an hour before").held;
    assert!(held > 0);
    same(&base, 7 * DAY + HOUR / 12, "just past the idle days");
    let all = walk(&mut index(&base, 9 * DAY), &base);
    assert!(
        all.iter().any(|(_, _, v)| matches!(v, Verdict::Remove(_))),
        "the scene reaches a removal: {all:?}"
    );
    // Back at the present: new work, a folder swapped for another, a new one and a damaged file.
    put("plain/a/late");
    same(&base, 9 * DAY, "late work");
    for hours in [10 * 24, 12 * 24, 16 * 24 - 2, 16 * 24 + 2] {
        same(&base, i64::from(hours) * HOUR, "late work grows old");
    }
    fs::remove_dir_all(root.join("renamed")).unwrap();
    fs::rename(base.join("aside/older"), root.join("renamed")).unwrap();
    same(&base, 9 * DAY, "another folder under the same name");
    put("fresh/f");
    same(&base, 9 * DAY, "a new folder");
    fs::write(base.join("settings").join(INDEX_FILE), "not an index").unwrap();
    assert_eq!(same(&base, 9 * DAY, "a damaged file").held, 0);
    fs::write(base.join("settings/settings.json"), "{}").unwrap();
    assert_eq!(same(&base, 9 * DAY, "new settings").held, 0);
    fs::remove_dir_all(&base).unwrap();
}

/// A judge with planted answers, which counts the questions it gets.
#[derive(Default)]
struct Planted {
    now: i64,
    context: u64,
    owner: u8,
    why: &'static str,
    gap: Option<i64>,
    asked: u32,
}

impl Judge for Planted {
    fn begin(&mut self) {}
    fn ask(&mut self, _: &str) -> Verdict {
        self.asked += 1;
        if let Some(g) = self.gap {
            swarmjanitor::due::note(g, 0);
        }
        if self.why.is_empty() {
            Verdict::Remove("idle".into())
        } else {
            Verdict::keep(self.why)
        }
    }
}

impl Facts for Planted {
    fn now_ms(&self) -> i64 {
        self.now
    }
    fn context(&mut self) -> u64 {
        self.context
    }
    fn owner_mark(&mut self, _: &str, _: Option<&str>) -> u8 {
        self.owner
    }
}

/// Puts `path` to a new index over `file` and says whether the judge was asked.
fn asked(file: &Path, path: &str, judge: Planted) -> bool {
    let mut j = Indexed::new(judge, file.to_path_buf());
    j.begin();
    j.ask_rule(path, None);
    j.end();
    j.counts.asked == 1
}

const YOUNG: &str = "changed too recently";

#[test]
fn a_line_is_due_on_its_time_its_owner_its_folder_and_the_context() {
    let base = scene("due");
    let file = base.join(INDEX_FILE);
    let path = base.join("root").to_str().unwrap().to_string();
    let at = |now| Planted {
        now,
        why: YOUNG,
        gap: Some(HOUR),
        ..Planted::default()
    };
    assert!(asked(&file, &path, at(1000)));
    assert!(!asked(&file, &path, at(1000 + HOUR - 1)));
    assert!(asked(&file, &path, at(1000 + HOUR)));
    assert!(asked(
        &file,
        &path,
        Planted {
            owner: 3,
            ..at(1000 + HOUR)
        }
    ));
    assert!(asked(
        &file,
        &path,
        Planted {
            context: 9,
            ..at(1000 + HOUR)
        }
    ));
    // No line is held past `MAX_HOLD_MS`, whatever the walk noted.
    let long = |now| Planted {
        gap: Some(30 * DAY),
        context: 9,
        ..at(now)
    };
    assert!(asked(&file, &path, long(2 * DAY)));
    assert!(!asked(&file, &path, long(2 * DAY + MAX_HOLD_MS / 2 - 1)));
    assert!(asked(&file, &path, long(2 * DAY + MAX_HOLD_MS)));
    // A file cut short holds nothing.
    let text = fs::read_to_string(&file).unwrap();
    for n in 0..text.len() - 1 {
        fs::write(&file, &text[..n]).unwrap();
        assert!(
            asked(&file, &path, long(2 * DAY + MAX_HOLD_MS)),
            "cut at {n}"
        );
    }
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn a_keep_that_no_file_time_explains_and_a_removal_are_asked_every_walk() {
    let base = scene("every");
    let file = base.join(INDEX_FILE);
    let path = base.join("root").to_str().unwrap().to_string();
    for why in [
        "",
        "its owner is alive: x",
        "a process has it open or works inside",
        "a lock is held inside",
        "uncommitted or untracked files",
        "a git checkout with local changes",
        "session records unreadable",
        "space is not low",
        "its rule is off",
        "a reason written tomorrow",
    ] {
        let planted = || Planted {
            why,
            gap: Some(HOUR),
            ..Planted::default()
        };
        assert!(asked(&file, &path, planted()), "{why}");
        assert!(asked(&file, &path, planted()), "{why}");
    }
    // A time keep with no noted change is asked again too.
    let no_gap = || Planted {
        why: YOUNG,
        ..Planted::default()
    };
    assert!(asked(&file, &path, no_gap()) && asked(&file, &path, no_gap()));
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn once_a_week_everything_is_asked_and_the_differences_counted() {
    let base = scene("weekly");
    let file = base.join(INDEX_FILE);
    let path = base.join("root").to_str().unwrap().to_string();
    let week = swarmjanitor::index::FULL_EVERY_MS;
    // A line written just before the week is out still holds when it is.
    let young = |now| Planted {
        now,
        why: YOUNG,
        gap: Some(DAY),
        ..Planted::default()
    };
    assert!(asked(&file, &path, young(0)));
    assert!(asked(&file, &path, young(week - HOUR)));
    let mut j = Indexed::new(
        Planted {
            why: "",
            ..young(week)
        },
        file.clone(),
    );
    j.begin();
    j.ask_rule(&path, None);
    j.end();
    assert_eq!((j.counts.asked, j.counts.differed), (1, 1));
    let line = j.day_line(week).unwrap();
    assert!(line.contains("\"full\":true,\"differed\":1"), "{line}");
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn an_unchecked_checkout_is_held_until_an_event_or_its_git_state_changes() {
    use swarmjanitor::events::Dirty;
    let base = scene("unchecked");
    let repo = base.join("root/repo");
    fs::create_dir_all(repo.join(".git/refs")).unwrap();
    fs::write(repo.join(".git/HEAD"), "a").unwrap();
    let path = repo.to_str().unwrap().to_string();
    let judge = Planted {
        why: "a git checkout that could not be checked",
        ..Planted::default()
    };
    let mut index = Indexed::new(judge, base.join("settings").join(INDEX_FILE));
    let held = |index: &mut Indexed<Planted>, dirty: Dirty| {
        index.note_events(&dirty);
        index.begin();
        index.ask_rule(&path, Some("no-rule-folder"));
        index.end();
        index.counts.held == 1
    };
    let quiet = Dirty::default;
    assert!(!held(&mut index, quiet()));
    assert!(held(&mut index, quiet()));
    // An event under the folder.
    let under = Dirty {
        folders: vec![format!("{path}/deep/er")],
        ..Dirty::default()
    };
    assert!(!held(&mut index, under));
    assert!(held(&mut index, quiet()));
    // An event elsewhere.
    let beside = Dirty {
        folders: vec![format!("{path}-other")],
        ..Dirty::default()
    };
    assert!(held(&mut index, beside));
    // The git state changes with no event: the test for places no event covers.
    fs::write(repo.join(".git/index"), "x").unwrap();
    assert!(!held(&mut index, quiet()));
    assert!(held(&mut index, quiet()));
    fs::write(repo.join(".git/HEAD"), "bb").unwrap();
    assert!(!held(&mut index, quiet()));
    fs::remove_dir_all(&base).unwrap();
}
