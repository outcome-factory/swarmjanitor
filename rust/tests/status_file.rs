//! One loop walk over a planted tree writes `status.json` in the format of `src/status.mjs` while the setting names rust,
//! and writes none while it names node (only the named engine writes).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use swarmjanitor::log::Log;
use swarmjanitor::run::{run_with, walk_look_spec, Judge, WalkJob};
use swarmjanitor::types::Verdict;

struct Planted;

impl Judge for Planted {
    fn begin(&mut self) {}
    fn ask(&mut self, path: &str) -> Verdict {
        if path.ends_with("/finished") {
            Verdict::Remove("its session is over".to_string())
        } else {
            Verdict::keep("its owner is alive: a made-up session")
        }
    }
    fn look_print(&mut self) -> Option<String> {
        Some("planted".to_string())
    }
    fn owner_of(&mut self, _path: &str) -> Option<(String, String)> {
        Some(("agent-made-up".to_string(), "session-made-up".to_string()))
    }
}

/// Plants a tree and walks it once; gives the settings folder.
fn walk(engine: &str) -> PathBuf {
    walk_times(engine, 1)
}

/// Plants a tree and walks it `times` times over one cache, so a later walk answers from the cache.
fn walk_times(engine: &str, times: usize) -> PathBuf {
    let base = std::env::temp_dir().join(format!(
        "sj-status-it-{engine}-{times}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let state = base.join("state");
    fs::create_dir_all(&state).unwrap();
    for name in ["finished", "live"] {
        let dir = base.join("scratch/s").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("work.txt"), "planted").unwrap();
    }
    fs::create_dir_all(base.join("repos/r/.git")).unwrap();
    fs::write(state.join("cache.json"), "{\"format\":4}\n").unwrap();
    fs::write(
        state.join("settings.json"),
        format!("{{\"engine\":\"{engine}\"}}\n"),
    )
    .unwrap();
    let (mut rest, mut level) = (|_: std::time::Duration| (), || None);
    let mut judge = Planted;
    let job = WalkJob {
        roots: vec![base.join("repos").to_string_lossy().into_owned()],
        every_turns: 100,
        cache_file: Some(state.join("cache.json")),
        owns_cache: true,
        look: Some(walk_look_spec(&state)),
        rest: &mut rest,
        level: &mut level,
        events: None,
        judge: Some(&mut judge),
        transcripts: None,
        look_rules: None,
        ask: None,
        scratch_root: Some(base.join("scratch").to_string_lossy().into_owned()),
        temp_roots: None,
        top_names: None,
    };
    let mut log = Log::new(Vec::new());
    run_with(&mut log, Some(1), Duration::ZERO, Some(job));
    for _ in 1..times {
        let job2 = WalkJob {
            roots: vec![base.join("repos").to_string_lossy().into_owned()],
            every_turns: 100,
            cache_file: Some(state.join("cache.json")),
            owns_cache: true,
            look: Some(walk_look_spec(&state)),
            rest: &mut rest,
            level: &mut level,
            events: None,
            judge: Some(&mut judge),
            transcripts: None,
            look_rules: None,
            ask: None,
            scratch_root: Some(base.join("scratch").to_string_lossy().into_owned()),
            temp_roots: None,
            top_names: None,
        };
        run_with(&mut log, Some(1), Duration::ZERO, Some(job2));
    }
    state
}

fn text_of(dir: &Path) -> String {
    fs::read_to_string(dir.join("status.json")).unwrap_or_default()
}

#[test]
fn a_walk_with_the_setting_at_rust_writes_the_status_file() {
    let state = walk("rust");
    let text = text_of(&state);
    let parsed = swarmjanitor::json::parse(&text).expect("status.json parses");
    assert!(
        parsed
            .get("at")
            .and_then(|a| a.as_str())
            .is_some_and(|a| a.ends_with('Z')),
        "{text}"
    );
    assert!(
        text.contains("\"kind\":\"session-scratch\""),
        "no scratch row: {text}"
    );
    assert!(
        text.contains("\"counts\":{\"clearable\":1,\"backstop\":0,\"never\":0,\"kept\":1}"),
        "{text}"
    );
    assert!(text.contains("/scratch/s/finished\""), "{text}");
    // Every listed folder, clearable too, is sized by `du`'s rule and counted as sized.
    assert!(
        text.contains("\"sized\":{\"clearable\":1,\"backstop\":0,\"never\":0,\"kept\":1}"),
        "{text}"
    );
    assert!(
        !text.contains("\"bytes\":{\"clearable\":0,\"backstop\":0,\"never\":0,\"kept\":0}"),
        "{text}"
    );
    let _ = fs::remove_dir_all(state.parent().unwrap());
}

#[test]
fn a_walk_with_the_setting_at_node_writes_no_status_file() {
    let state = walk("node");
    assert!(!state.join("status.json").exists());
    let _ = fs::remove_dir_all(state.parent().unwrap());
}

#[test]
fn folders_answered_from_the_cache_name_their_agent_and_session() {
    // The second walk answers the kept folder from the cache the first one wrote.
    let state = walk_times("rust", 2);
    let text = text_of(&state);
    assert!(text.contains("/scratch/s/live\""), "{text}");
    assert!(text.contains("agent-made-up"), "{text}");
    assert!(text.contains("session-made-up"), "{text}");
    assert!(!text.contains("\"agent\":null"), "{text}");
    let _ = fs::remove_dir_all(state.parent().unwrap());
}
