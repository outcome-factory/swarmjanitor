//! The folder rules of the shared temp, cache and board folders are found by the loop's extra search and judged.

use std::fs;

use swarmjanitor::extrarules::{Extras, Sources};
use swarmjanitor::judge::Look;
use swarmjanitor::types::Verdict;

fn temp(name: &str) -> String {
    let d = std::env::temp_dir().join(format!("sj-extra-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    fs::canonicalize(&d).unwrap().display().to_string()
}

fn quiet_look(uid: u32) -> Look {
    Look {
        read: true,
        now_ms: swarmjanitor::log::now_ms() + 24 * 3_600_000,
        user_id: uid,
        cwds: Some(Vec::new()),
        open_paths: Some(Vec::new()),
        procs: Some(Vec::new()),
        protected: Some(Vec::new()),
        ..Look::default()
    }
}

fn only<'a>(root: &'a str, rules: &[&str]) -> Sources<'a> {
    use std::os::unix::fs::MetadataExt;
    Sources {
        home: root,
        registry: "/nonexistent",
        repo_roots: "none",
        uid: fs::metadata(root).unwrap().uid(),
        on: rules.iter().map(|r| r.to_string()).collect(),
        test_dirs: "",
        module_dirs: "",
        playwright_root: None,
        works: Vec::new(),
        worktrees: Vec::new(),
        names_run: &|_| false,
    }
}

#[test]
fn a_test_folder_of_an_ended_run_goes_and_every_guard_keeps_it() {
    let root = temp("tests");
    let path = format!("{root}/999999999-run");
    fs::create_dir_all(&path).unwrap();
    let s = Sources {
        test_dirs: &root,
        ..only(&root, &["test-folders"])
    };
    let mut extras = Extras::default();
    assert_eq!(
        extras.find(&s, &quiet_look(s.uid)),
        vec![(path.clone(), "test-folders")]
    );
    let judge = |look: &Look| extras.judge_as(&path, "test-folders", look).unwrap();
    let look = quiet_look(s.uid);
    assert!(matches!(judge(&look), Verdict::Remove(_)));
    let mut inside = quiet_look(s.uid);
    inside.cwds = Some(vec![path.clone()]);
    assert!(judge(&inside).is_keep());
    let mut named = quiet_look(s.uid);
    named.procs = Some(vec![swarmjanitor::types::ProcRef {
        pid: 7,
        ppid: 1,
        uid: s.uid,
        command: format!("run {path}/x"),
        started_ms: 0,
    }]);
    assert!(judge(&named).is_keep());
    assert!(judge(&quiet_look(s.uid + 1)).is_keep());
    let mut history = quiet_look(s.uid);
    history.never_reached = vec![("Claude session history".to_string(), root.clone())];
    assert!(judge(&history).is_keep());
    fs::write(format!("{path}/index.lock"), "").unwrap();
    assert!(judge(&look).is_keep());
    fs::remove_file(format!("{path}/index.lock")).unwrap();
    fs::create_dir(format!("{path}/.git")).unwrap();
    assert!(judge(&look).is_keep());
    assert!(extras.judge_as(&path, "temp-entries", &look).is_none());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_module_cache_and_a_browser_build_no_project_needs_are_found_and_go() {
    let root = temp("caches");
    let repo = format!("{root}/code/app");
    for d in [
        format!("{repo}/.git"),
        format!("{repo}/node_modules/playwright-core"),
        format!("{root}/mc/aaaaaaaa1111/node_modules"),
        format!("{root}/pw/chromium-1100"),
        format!("{root}/pw/chromium-1200"),
    ] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(format!("{repo}/.git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(
        format!("{repo}/node_modules/playwright-core/browsers.json"),
        r#"{"browsers":[{"name":"chromium","revision":"1200"}]}"#,
    )
    .unwrap();
    let registry = format!("{root}/registry.json");
    fs::write(
        &registry,
        format!(r#"{{"worktrees":{{"a":{{"baseRepo":"{repo}","path":"{repo}"}}}}}}"#),
    )
    .unwrap();
    let modules = format!("{root}/mc");
    let s = Sources {
        registry: &registry,
        module_dirs: &modules,
        playwright_root: Some(format!("{root}/pw")),
        ..only(&root, &["module-caches", "playwright-browsers"])
    };
    let mut extras = Extras::default();
    let look = quiet_look(s.uid);
    let got: Vec<(String, &str, bool)> = extras
        .find(&s, &look)
        .into_iter()
        .map(|(p, r)| {
            let goes = matches!(extras.judge_as(&p, r, &look), Some(Verdict::Remove(_)));
            (p, r, goes)
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (
                format!("{root}/pw/chromium-1100"),
                "playwright-browsers",
                true
            ),
            (
                format!("{root}/pw/chromium-1200"),
                "playwright-browsers",
                false
            ),
            (format!("{modules}/aaaaaaaa1111"), "module-caches", true),
        ]
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_folders_of_a_board_are_listed_and_left_to_the_owner_readers() {
    let root = temp("boards");
    for d in ["work/abc-1", "wt/run-1", "wt/run-2"] {
        fs::create_dir_all(format!("{root}/{d}")).unwrap();
    }
    let s = Sources {
        works: vec![format!("{root}/work")],
        worktrees: vec![format!("{root}/wt")],
        names_run: &|p| p.ends_with("run-1"),
        ..only(&root, &["closed-ticket-folders", "finished-board-runs"])
    };
    let mut extras = Extras::default();
    let look = quiet_look(s.uid);
    assert_eq!(
        extras.find(&s, &look),
        vec![
            (format!("{root}/work/abc-1"), "closed-ticket-folders"),
            (format!("{root}/wt/run-1"), "finished-board-runs"),
        ]
    );
    assert!(extras
        .judge_as(
            &format!("{root}/work/abc-1"),
            "closed-ticket-folders",
            &look
        )
        .is_none());
    let _ = fs::remove_dir_all(&root);
}
