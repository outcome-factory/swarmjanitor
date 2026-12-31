//! The maker of a folder (`makers.rs`) is what `src/makers.mjs` gives: each case of the fixture, which
//! `test/makers-parity.test.mjs` holds the Node engine to.

use std::fs;
use std::path::Path;
use swarmjanitor::json::{self, Json};
use swarmjanitor::makers::{git_source, maker_of};

#[test]
fn each_planted_folder_has_the_maker_node_gives() {
    let text = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/maker-expected.json"),
    )
    .unwrap();
    let cases = json::parse(&text).unwrap();
    assert!(cases.arr().len() > 20);
    for c in cases.arr() {
        let s = |k: &str| c.get(k).and_then(Json::as_str).unwrap().to_string();
        let (rule, path) = (s("rule"), s("path"));
        let got = maker_of(false, &path, &rule, |_| "unknown".to_string()).render();
        let want = c.get("maker").unwrap().render();
        assert_eq!(
            json::parse(&got).unwrap(),
            json::parse(&want).unwrap(),
            "{rule} {path}"
        );
        assert_eq!(got, want, "key order: {rule} {path}");
    }
}

#[test]
fn each_planted_process_has_the_maker_node_gives() {
    let text = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/maker-process-expected.json"),
    )
    .unwrap();
    let cases = json::parse(&text).unwrap();
    assert!(cases.arr().len() > 5);
    for c in cases.arr() {
        let s = |k: &str| c.get(k).and_then(Json::as_str).unwrap().to_string();
        let (rule, command) = (s("rule"), s("command"));
        let got = maker_of(true, &command, &rule, |_| "unknown".to_string()).render();
        assert_eq!(got, c.get("maker").unwrap().render(), "{command}");
    }
}

#[test]
fn the_source_is_the_origin_remote_of_a_checkout_or_a_linked_worktree() {
    let root = std::env::temp_dir().join(format!("sj-maker-src-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let main = root.join("main");
    fs::create_dir_all(main.join(".git/worktrees/w")).unwrap();
    fs::write(
        main.join(".git/config"),
        "[core]\n\tbare = false\n[remote \"origin\"]\n\turl = git@example.test:acme/tool.git\n[branch \"x\"]\n\turl = nope\n",
    )
    .unwrap();
    assert_eq!(git_source(&main), "example.test/acme/tool");
    let linked = root.join("linked");
    fs::create_dir_all(&linked).unwrap();
    fs::write(
        linked.join(".git"),
        format!("gitdir: {}/main/.git/worktrees/w\n", root.display()),
    )
    .unwrap();
    fs::write(main.join(".git/worktrees/w/commondir"), "../..\n").unwrap();
    assert_eq!(git_source(&linked), "example.test/acme/tool");
    fs::write(
        main.join(".git/config"),
        "[remote \"origin\"]\n\turl = https://user:pw@example.test/acme/tool.git\n",
    )
    .unwrap();
    assert_eq!(git_source(&main), "example.test/acme/tool");
    assert_eq!(git_source(&root.join("none")), "unknown");
    let _ = fs::remove_dir_all(&root);
}
