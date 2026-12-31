//! Which rule owns a folder is decided again from the disk before a removal (`src/ownnow.rs`): what the walk's kept
//! list does not know yet is not removed under another rule.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;
use swarmjanitor::foldwalk::TempRoots;
use swarmjanitor::log::Log;
use swarmjanitor::run::{self, Go, Judge, WalkJob};
use swarmjanitor::types::Verdict;

/// Lets everything go, notes what was handed to removal, and may give a folder a `.git` while it is being judged.
struct LetGo {
    late: PathBuf,
    removed: std::rc::Rc<RefCell<Vec<String>>>,
}

impl Judge for LetGo {
    fn begin(&mut self) {}
    fn ask(&mut self, path: &str) -> Verdict {
        if self.late.to_str() == Some(path) {
            fs::create_dir_all(self.late.join(".git")).unwrap();
        }
        Verdict::Remove("planted".into())
    }
    fn act_removes(&mut self, goes: Vec<Go>, _now: i64) -> Vec<String> {
        self.removed
            .borrow_mut()
            .extend(goes.into_iter().map(|g| g.path));
        Vec::new()
    }
}

fn walk(base: &std::path::Path, late: &str) -> Vec<String> {
    let home = base.join("home").to_str().unwrap().to_string();
    let removed = std::rc::Rc::new(RefCell::new(Vec::new()));
    let mut judge = LetGo {
        late: base.join("home").join(late),
        removed: removed.clone(),
    };
    let (mut level, mut rest) = (|| None, |_: Duration| ());
    let mut top = |_: &str| Some(vec!["f".to_string()]);
    let job = WalkJob {
        roots: vec![home.clone()],
        scratch_root: None,
        temp_roots: Some(TempRoots {
            scratch_root: None,
            user_temp: None,
            shared_temp: None,
            backstop: vec![home.clone()],
            uid: swarmjanitor::current_uid(),
            skip: Vec::new(),
            user_temp_ok: |_| false,
            shared_temp_ok: |_| false,
            next: 0,
        }),
        top_names: Some(&mut top),
        every_turns: 900,
        cache_file: Some(base.join("settings/cache.json")),
        owns_cache: true,
        look: None,
        level: &mut level,
        rest: &mut rest,
        events: None,
        judge: Some(&mut judge),
        transcripts: None,
        ask: None,
        look_rules: None,
    };
    run::run_with(
        &mut Log::new(Vec::new()),
        Some(1),
        Duration::ZERO,
        Some(job),
    );
    let mut got: Vec<String> = removed
        .borrow()
        .iter()
        .map(|p| p.strip_prefix(&format!("{home}/")).unwrap().to_string())
        .collect();
    got.sort();
    got
}

#[test]
fn what_the_kept_list_does_not_know_yet_is_not_removed_under_another_rule() {
    let base = fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("sj-own-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let home = base.join("home");
    fs::create_dir_all(base.join("settings")).unwrap();
    fs::write(base.join("settings/settings.json"), "{\"engine\":\"rust\"}").unwrap();
    fs::create_dir_all(home.join("plain")).unwrap();
    fs::write(home.join("plain/other"), "x").unwrap();
    // The first walk writes the list: no repository, no copy.
    assert_eq!(walk(&base, "none"), ["plain"]);

    // A copy, a holder of one, a repository, a holder of one and a worktree, none of them in the list.
    for d in ["copy", "box/copy", "new/.git", "holds/new/.git", "wt"] {
        fs::create_dir_all(home.join(d)).unwrap();
    }
    fs::write(home.join("copy/f"), "x").unwrap();
    fs::write(home.join("box/copy/f"), "x").unwrap();
    let admin = home.join("old/.git/worktrees/wt");
    fs::create_dir_all(&admin).unwrap();
    fs::write(
        admin.join("gitdir"),
        format!("{}\n", home.join("wt/.git").display()),
    )
    .unwrap();
    fs::write(
        home.join("wt/.git"),
        format!("gitdir: {}\n", admin.display()),
    )
    .unwrap();
    // `late` gets its `.git` while it is judged.
    fs::create_dir_all(home.join("late")).unwrap();

    let got = walk(&base, "late");
    // The worktree is the worktrees rule's own; the copy that the new list names is the plain-copy rule's own.
    let others: Vec<&String> = got.iter().filter(|p| *p != "wt").collect();
    // The new process swept the folders, so the copies are listed for their own rule.
    assert_eq!(others, ["box/copy", "copy", "plain"], "{got:?}");
    // The list is looked for again after a folder was held, so the copy is now the plain-copy rule's to judge.
    let got = walk(&base, "none");
    assert!(got.contains(&"copy".to_string()), "{got:?}");
    // The holders of a copy and of a repository stay, whatever the list names.
    for kept in ["box", "holds", "new", "late"] {
        assert!(!got.contains(&kept.to_string()), "{kept}: {got:?}");
    }
    // A copy made deep inside a folder after the list was written keeps the whole folder.
    fs::create_dir_all(home.join("plain/a/b/child")).unwrap();
    fs::write(home.join("plain/a/b/child/f"), "x").unwrap();
    assert!(!walk(&base, "none").contains(&"plain".to_string()));
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn every_rule_keeps_what_became_someone_elses() {
    use swarmjanitor::ownnow::{OwnNow, Places};
    let base = fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("sj-own-rules-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let at = |p: &str| base.join(p).to_str().unwrap().to_string();
    for d in [
        "home/repo/.git",
        "home/repo/node_modules",
        "home/copy",
        "scratch/s/1",
        "temp/e",
    ] {
        fs::create_dir_all(base.join(d)).unwrap();
    }
    fs::write(base.join("home/copy/f"), "x").unwrap();
    let (roots, scratch, temp) = (vec![at("home")], at("scratch"), at("temp"));
    let mut top = |_: &str| Some(vec!["f".to_string()]);
    let mut keeps = |path: &str, rule: &str| {
        let mut own = OwnNow::new(Places {
            roots: &roots,
            scratch_root: Some(&scratch),
            temp_roots: vec![&temp],
            boards: Vec::new(),
        });
        own.keeps(&at(path), Some(rule), Some(&mut top)).is_some()
    };
    for rule in [
        "no-rule-folder",
        "temp-entries",
        "private-tmp-folders",
        "session-scratch",
    ] {
        assert!(keeps("home/copy", rule), "a copy under {rule}");
        assert!(
            keeps("temp", rule) && keeps("home", rule),
            "a root under {rule}"
        );
        assert!(keeps("scratch/s", rule), "a scratch group under {rule}");
        assert!(
            !keeps("temp/e", rule),
            "an entry of nobody else under {rule}"
        );
    }
    assert!(!keeps("home/copy", "plain-copies"));
    assert!(keeps("scratch/s/1", "temp-entries") && !keeps("scratch/s/1", "session-scratch"));
    // A repository deep inside: a rule that asks no git keeps the folder, a temp rule leaves it to its git look.
    fs::create_dir_all(base.join("temp/e/x/y/.git")).unwrap();
    fs::create_dir_all(base.join("home/repo/node_modules/dep/.git")).unwrap();
    assert!(keeps("temp/e", "no-rule-folder") && !keeps("temp/e", "temp-entries"));
    assert!(keeps("home/repo/node_modules", "rebuildable-folders"));
    fs::remove_dir_all(base.join("home/repo/node_modules/dep")).unwrap();
    // A part that cannot be read keeps.
    let shut = base.join("temp/e/shut");
    fs::create_dir_all(&shut).unwrap();
    let mode = |m| std::os::unix::fs::PermissionsExt::from_mode(m);
    fs::set_permissions(&shut, mode(0o000)).unwrap();
    assert!(keeps("temp/e", "temp-entries"));
    fs::set_permissions(&shut, mode(0o700)).unwrap();
    // A rebuildable folder of a repository is its rule's; the repository itself is not a plain copy any more.
    assert!(!keeps("home/repo/node_modules", "rebuildable-folders"));
    assert!(keeps("home/repo/node_modules", "no-rule-folder"));
    assert!(keeps("home/repo", "plain-copies"));
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn a_process_inside_or_naming_a_folder_keeps_it() {
    use swarmjanitor::ownnow::in_use;
    let cwds = vec!["/x/entry/deep".to_string()];
    let lines = ["node server.js --data=/x/named/f"];
    let asked = |p: &str| in_use(p, &cwds, lines.iter().copied());
    assert!(asked("/x/entry").is_some() && asked("/x/entry/deep").is_some());
    assert!(asked("/x/named").is_some());
    assert!(asked("/x/entry2").is_none() && asked("/x/free").is_none());
}
