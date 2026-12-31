//! The rules the walk does not list on its own are found and asked, their switches, and the removals of a walk: the
//! fresh read before each one, the loose temp files and the rule's `idleDays` mark. Every folder and process is the
//! test's own.

use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use swarmjanitor::clean::{Cleaner, CleaningJudge};
use swarmjanitor::extrarules::{Extras, Sources};
use swarmjanitor::judge::Look;
use swarmjanitor::lookread::{Judging, SessionPaths};
use swarmjanitor::run::{Go, Judge};
use swarmjanitor::types::Verdict;

/// A home folder of the test, with its own settings folder that names the Rust engine.
struct Scene {
    home: PathBuf,
}

impl Scene {
    fn new(tag: &str) -> Scene {
        let h = std::env::temp_dir().join(format!("sj-extra-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&h);
        fs::create_dir_all(h.join("settings")).unwrap();
        fs::write(h.join("settings/settings.json"), r#"{"engine":"rust"}"#).unwrap();
        Scene {
            home: fs::canonicalize(&h).unwrap(),
        }
    }

    fn at(&self, rel: &str) -> String {
        if rel.is_empty() {
            return self.home.display().to_string();
        }
        self.home.join(rel).display().to_string()
    }

    fn uid(&self) -> u32 {
        fs::metadata(&self.home).unwrap().uid()
    }

    fn rules(&self, json: &str) {
        fs::write(self.home.join("settings/rules.json"), json).unwrap();
    }

    fn judging(&self) -> Judging {
        Judging::new(
            SessionPaths::under(&self.at("")),
            None,
            self.uid(),
            Some(self.home.join("settings")),
        )
        // Everything in the temp folder is unchanged since a "restart" an hour from now.
        .with_boot_ms(swarmjanitor::log::now_ms() + 3_600_000)
    }

    fn cleaning(&self, judging: Judging) -> CleaningJudge<Judging> {
        let cleaner = Cleaner::new(&self.home.join("settings"), swarmjanitor::log::now_ms());
        CleaningJudge::new(judging, cleaner)
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Judges `path` under `rule`, runs `between`, then lets the walk act on the `Remove`. Gives the act lines.
fn judge_then_act<T>(
    j: &mut CleaningJudge<Judging>,
    path: &str,
    rule: &str,
    between: impl FnOnce() -> T,
) -> (Vec<String>, T) {
    j.begin();
    let judged = swarmjanitor::act::judged_print(path);
    let why = match j.ask_rule(path, Some(rule)).0 {
        Verdict::Remove(w) => w,
        v => panic!("not let go: {v:?}"),
    };
    let held = between();
    let lines = j.act_removes(
        vec![Go {
            path: path.to_string(),
            rule: Some(rule.to_string()),
            why,
            judged,
            owner: None,
        }],
        swarmjanitor::log::now_ms(),
    );
    j.end();
    (lines, held)
}

#[cfg(target_os = "macos")]
#[test]
fn a_process_that_moves_in_after_the_judging_keeps_the_folder() {
    let s = Scene::new("cwd");
    let work = s.at("work");
    fs::create_dir_all(&work).unwrap();
    let mut j = s.cleaning(s.judging());
    let (lines, _child) = judge_then_act(&mut j, &work, "no-rule-folder", || {
        Running(
            Command::new("/bin/sleep")
                .arg("30")
                .current_dir(&work)
                .spawn()
                .unwrap(),
        )
    });
    assert!(Path::new(&work).exists(), "{lines:?}");
}

#[cfg(target_os = "macos")]
#[test]
fn a_process_that_names_the_folder_after_the_judging_keeps_it() {
    let s = Scene::new("args");
    let work = s.at("work");
    fs::create_dir_all(&work).unwrap();
    let mut j = s.cleaning(s.judging());
    let (lines, _child) = judge_then_act(&mut j, &work, "no-rule-folder", || {
        Running(
            Command::new("/bin/sh")
                .args(["-c", "sleep 30; :", "build", &work])
                .current_dir("/")
                .spawn()
                .unwrap(),
        )
    });
    assert!(Path::new(&work).exists(), "{lines:?}");
}

#[cfg(target_os = "macos")]
#[test]
fn a_read_older_than_a_few_seconds_is_taken_again_within_a_batch() {
    let s = Scene::new("age");
    let (a, b) = (s.at("a"), s.at("b"));
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    let mut j = s.judging();
    j.begin();
    assert!(matches!(
        j.recheck_rule(&a, Some("no-rule-folder")).0,
        Verdict::Remove(_)
    ));
    let _child = Running(
        Command::new("/bin/sleep")
            .arg("30")
            .current_dir(&b)
            .spawn()
            .unwrap(),
    );
    std::thread::sleep(std::time::Duration::from_millis(3_500));
    let v = j.recheck_rule(&b, Some("no-rule-folder")).0;
    assert!(matches!(v, Verdict::Keep(_)), "{v:?}");
}

#[cfg(target_os = "macos")]
#[test]
fn a_loose_file_really_goes_and_a_link_and_a_changed_file_stay() {
    let s = Scene::new("file");
    let file = s.at("note.txt");
    fs::write(&file, "x").unwrap();
    let mut j = s.cleaning(s.judging());
    let (lines, ()) = judge_then_act(&mut j, &file, "private-tmp-folders", || ());
    assert!(!Path::new(&file).exists(), "{lines:?}");
    assert!(lines[0].contains("\"done\":true"), "{lines:?}");

    // Changed between the judging and the act.
    fs::write(&file, "x").unwrap();
    let (lines, ()) = judge_then_act(&mut j, &file, "private-tmp-folders", || {
        fs::write(&file, "new work").unwrap()
    });
    assert_eq!(fs::read_to_string(&file).unwrap(), "new work", "{lines:?}");

    // Swapped for a link: the link's target stays, and so does the link.
    let target = s.at("target.txt");
    fs::write(&target, "keep").unwrap();
    let (lines, ()) = judge_then_act(&mut j, &file, "private-tmp-folders", || {
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&target, &file).unwrap();
    });
    assert_eq!(fs::read_to_string(&target).unwrap(), "keep", "{lines:?}");
    assert!(
        fs::symlink_metadata(&file).unwrap().is_symlink(),
        "{lines:?}"
    );
}

#[test]
fn another_users_file_stays() {
    let s = Scene::new("other");
    let file = s.at("theirs.txt");
    fs::write(&file, "x").unwrap();
    let print = swarmjanitor::act::judged_print(&file).unwrap();
    let gone = swarmjanitor::sys::remove_judged_file(Path::new(&file), s.uid() + 1, &|m| {
        swarmjanitor::act::file_print(m) == print
    });
    assert!(gone.is_err() && Path::new(&file).exists());
    // The judge of a temp entry keeps it too.
    let mut j = Judging::new(
        SessionPaths::under(&s.at("")),
        None,
        s.uid() + 1,
        Some(s.home.join("settings")),
    )
    .with_boot_ms(swarmjanitor::log::now_ms() + 3_600_000)
    .with_no_processes();
    j.begin();
    let v = j.ask_rule(&file, Some("private-tmp-folders")).0;
    assert!(
        matches!(&v, Verdict::Keep(w) if w.contains("another user")),
        "{v:?}"
    );
}

#[test]
fn the_idle_days_mark_of_the_rule_is_used() {
    let s = Scene::new("mark");
    let file = s.at("note.txt");
    fs::write(&file, "x").unwrap();
    // Ten days from now, with no restart since: the file is older than 7 days and younger than 14.
    let ask = |rules: &str| {
        s.rules(rules);
        let mut j = s
            .judging()
            .with_boot_ms(0)
            .with_low_space(false)
            .with_clock_ahead_ms(10 * 86_400_000)
            .with_no_processes();
        j.begin();
        j.ask_rule(&file, Some("private-tmp-folders")).0
    };
    let v = ask("{}");
    assert!(matches!(v, Verdict::Remove(_)), "{v:?}");
    let v = ask(r#"{"private-tmp-folders":{"marks":{"idleDays":14}}}"#);
    assert!(matches!(v, Verdict::Keep(_)), "{v:?}");
}

fn look() -> Look {
    Look {
        read: true,
        now_ms: swarmjanitor::log::now_ms() + 2 * 3_600_000,
        low_space: true,
        cwds: Some(Vec::new()),
        open_paths: Some(Vec::new()),
        procs: Some(Vec::new()),
        protected: Some(Vec::new()),
        owners_readable: true,
        ..Look::default()
    }
}

fn filled(path: &str) {
    fs::create_dir_all(path).unwrap();
    fs::write(format!("{path}/blob"), vec![1u8; 2 * 1024 * 1024]).unwrap();
}

/// A repository under the home folder with a linked worktree that holds `node_modules` and `.build`.
fn repository(s: &Scene) -> (String, String) {
    let repo = s.at("code/app");
    let wt = s.at("code/app-wt");
    let admin = format!("{repo}/.git/worktrees/app-wt");
    fs::create_dir_all(&admin).unwrap();
    fs::create_dir_all(format!("{wt}/node_modules")).unwrap();
    fs::create_dir_all(format!("{wt}/.build")).unwrap();
    fs::write(format!("{repo}/.git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(format!("{admin}/HEAD"), "ref: refs/heads/topic\n").unwrap();
    fs::write(format!("{admin}/gitdir"), format!("{wt}/.git\n")).unwrap();
    fs::write(format!("{wt}/.git"), format!("gitdir: {admin}\n")).unwrap();
    (wt, repo)
}

fn found(s: &Scene, extras: &mut Extras, on: &[&str]) -> Vec<(String, &'static str)> {
    let home = s.at("");
    let registry = s.at("none.json");
    fs::write(&registry, r#"{"worktrees":{}}"#).unwrap();
    let roots = s.at("code");
    let sources = Sources {
        home: &home,
        registry: &registry,
        repo_roots: &roots,
        uid: s.uid(),
        on: on.iter().map(|r| r.to_string()).collect::<HashSet<_>>(),
        test_dirs: "",
        module_dirs: "",
        playwright_root: None,
        works: Vec::new(),
        worktrees: Vec::new(),
        names_run: &|_| false,
    };
    extras.find(&sources, &look())
}

#[test]
fn each_of_the_five_rules_finds_and_judges_only_while_it_is_on() {
    let s = Scene::new("switch");
    let (wt, _) = repository(&s);
    let dev = s.at("Library/Caches/Homebrew");
    filled(&dev);
    let mut extras = Extras::default();
    let paths = |f: &[(String, &'static str)]| -> Vec<(String, &'static str)> {
        let mut f: Vec<_> = f
            .iter()
            .filter(|(p, _)| p.starts_with(&s.at("")))
            .cloned()
            .collect();
        f.sort();
        f
    };
    let nm = format!("{wt}/node_modules");
    let build = format!("{wt}/.build");
    assert_eq!(
        paths(&found(&s, &mut extras, &["idle-node-modules"])),
        vec![(nm.clone(), "idle-node-modules")]
    );
    assert!(extras.judge(&build, &look()).is_none(), "its rule is off");
    assert_eq!(
        paths(&found(&s, &mut extras, &["rebuildable-folders"])),
        vec![
            (build.clone(), "rebuildable-folders"),
            (nm.clone(), "rebuildable-folders")
        ]
    );
    assert_eq!(
        paths(&found(&s, &mut extras, &["dev-caches"])),
        vec![(dev.clone(), "dev-caches")]
    );
    assert!(paths(&found(&s, &mut extras, &[])).is_empty());
    assert!(extras.judge(&dev, &look()).is_none());
    // uv and chrome read places outside the test's home: nothing is found while they are off, and no act follows here.
    for on in ["uv-cache-entries", "chrome-copies"] {
        assert!(paths(&found(&s, &mut extras, &[on])).is_empty());
    }
}

fn git(dir: &str, args: &[&str]) {
    let done = Command::new("git")
        .args([
            "-C",
            dir,
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
        ])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(done.status.success(), "git {args:?}: {done:?}");
}

#[test]
fn with_only_idle_node_modules_on_its_keep_stands() {
    let s = Scene::new("fallback");
    let (repo, wt) = (s.at("code/app"), s.at("code/app-wt"));
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    fs::write(format!("{repo}/.gitignore"), "node_modules\n").unwrap();
    fs::write(format!("{repo}/package.json"), "{}").unwrap();
    fs::write(format!("{repo}/package-lock.json"), "{}").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "base"]);
    git(&repo, &["worktree", "add", "-q", "-b", "topic", &wt]);
    let nm = format!("{wt}/node_modules");
    fs::create_dir_all(&nm).unwrap();
    // A checkout in use lately, its folder not changed for an hour: the idle rule keeps it.
    let mut l = look();
    l.now_ms = swarmjanitor::log::now_ms() + 3_600_000;
    let mut extras = Extras::default();
    found(&s, &mut extras, &["idle-node-modules"]);
    let v = extras.judge(&nm, &l);
    assert!(matches!(v, Some(Verdict::Keep(_))), "{v:?}");
    // With rebuildable-folders on too, its judge lets the same folder go.
    found(
        &s,
        &mut extras,
        &["idle-node-modules", "rebuildable-folders"],
    );
    let v = extras.judge(&nm, &l);
    assert!(matches!(v, Some(Verdict::Remove(_))), "{v:?}");
}

#[test]
fn a_folder_no_rule_reaches_is_kept_whatever_rule_found_it() {
    let s = Scene::new("never");
    let dev = s.at("Library/Caches/Homebrew");
    filled(&dev);
    let mut extras = Extras::default();
    found(&s, &mut extras, &["dev-caches"]);
    assert!(matches!(
        extras.judge(&dev, &look()),
        Some(Verdict::Remove(_))
    ));
    let mut l = look();
    l.never_reached = vec![("app data".to_string(), s.at("Library"))];
    let v = extras.judge(&dev, &l);
    assert!(
        matches!(&v, Some(Verdict::Keep(w)) if w.contains("no rule reaches app data")),
        "{v:?}"
    );
}

#[test]
fn a_developer_cache_goes_only_while_space_is_low_and_off_the_protected_list() {
    let s = Scene::new("dev");
    let dev = s.at("Library/Caches/Homebrew");
    filled(&dev);
    let mut extras = Extras::default();
    found(&s, &mut extras, &["dev-caches"]);
    let mut l = look();
    l.low_space = false;
    assert!(matches!(extras.judge(&dev, &l), Some(Verdict::Keep(_))));
    l.low_space = true;
    assert!(matches!(extras.judge(&dev, &l), Some(Verdict::Remove(_))));
    l.protected = Some(vec![dev.clone()]);
    assert!(matches!(extras.judge(&dev, &l), Some(Verdict::Keep(_))));
    assert!(extras.judge("/elsewhere", &l).is_none());
}

#[test]
fn a_running_brew_keeps_its_cache() {
    let s = Scene::new("brew");
    let dev = s.at("Library/Caches/Homebrew");
    filled(&dev);
    let mut extras = Extras::default();
    found(&s, &mut extras, &["dev-caches"]);
    for command in [
        "/bin/bash -p /opt/homebrew/Library/Homebrew/brew.sh install x",
        "/usr/bin/ruby -W1 --disable=gems,rubyopt /opt/homebrew/Library/Homebrew/brew.rb install x",
    ] {
        let mut l = look();
        l.procs = Some(vec![swarmjanitor::types::ProcRef {
            pid: 9,
            ppid: 1,
            uid: s.uid(),
            command: command.to_string(),
            started_ms: 0,
        }]);
        let v = extras.judge(&dev, &l);
        assert!(
            matches!(&v, Some(Verdict::Keep(w)) if w.contains("running")),
            "{v:?}"
        );
    }
}

#[test]
fn only_the_hub_of_the_hugging_face_cache_is_found() {
    let s = Scene::new("hf");
    filled(&s.at(".cache/huggingface/hub"));
    fs::write(s.at(".cache/huggingface/token"), "t").unwrap();
    let mut extras = Extras::default();
    let got: Vec<String> = found(&s, &mut extras, &["dev-caches"])
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    assert_eq!(got, vec![s.at(".cache/huggingface/hub")]);
}

#[cfg(target_os = "macos")]
#[test]
fn a_found_item_is_removed_from_the_search_to_the_disk() {
    let s = Scene::new("real");
    s.rules(
        r#"{"chrome-copies":{"on":false},"uv-cache-entries":{"on":false},"idle-node-modules":{"on":false},"rebuildable-folders":{"on":false}}"#,
    );
    let dev = s.at(".cache/pre-commit");
    filled(&dev);
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 3600);
    fs::File::open(format!("{dev}/blob"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    fs::File::open(&dev).unwrap().set_modified(old).unwrap();
    let mut j = s.cleaning(s.judging().with_extras().with_low_space(true));
    j.begin();
    let got = j.find_extra();
    assert_eq!(got, vec![(dev.clone(), "dev-caches")]);
    let (lines, ()) = judge_then_act(&mut j, &dev, "dev-caches", || ());
    assert!(!Path::new(&dev).exists(), "{lines:?}");
}

#[test]
fn a_protected_folder_is_kept_by_every_rule_with_what_is_inside_it_and_what_holds_it() {
    let s = Scene::new("protected");
    for d in [
        "kept/run",
        "slash/run",
        "holds/inner/listed",
        "kept-not/run",
    ] {
        fs::create_dir_all(s.at(d)).unwrap();
    }
    s.rules(&format!(
        r#"{{"protected":["{}","{}/","{}"]}}"#,
        s.at("kept"),
        s.at("slash"),
        s.at("holds/inner/listed")
    ));
    let mut j = s.judging();
    j.begin();
    let rules = [
        None,
        Some("temp-entries"),
        Some("private-tmp-folders"),
        Some("session-scratch"),
        Some("plain-copies"),
        Some("worktrees"),
        Some("finished-board-runs"),
    ];
    let upper = s.at("kept").to_uppercase();
    for rel in ["kept", "kept/run", "slash", "slash/run", "holds"] {
        for rule in rules {
            let v = j.ask_rule(&s.at(rel), rule).0;
            assert!(
                matches!(&v, Verdict::Keep(w) if w.starts_with("it is protected (")),
                "{rel} {rule:?} {v:?}"
            );
        }
    }
    let v = j.ask_rule(&upper, None).0;
    assert!(
        matches!(&v, Verdict::Keep(w) if w.starts_with("it is protected (")),
        "{v:?}"
    );
    let v = j.ask_rule(&s.at("kept-not/run"), Some("temp-entries")).0;
    assert!(
        !matches!(&v, Verdict::Keep(w) if w.contains("protected")),
        "{v:?}"
    );
    j.end();
}
