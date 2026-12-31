//! The walk as `main.rs` wires it (the owned cache, the look spec of the engine, the judge inside a `CleaningJudge`
//! that shares its cleaner with the process job) removes the folder its judge lets go, keeps the live one, and removes
//! nothing while the setting names the Node engine. The judge's answers are planted: a Linux run cannot read processes.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use swarmjanitor::clean::{Cleaner, CleaningJudge};
use swarmjanitor::log::Log;
use swarmjanitor::run::{run_with, walk_look_spec, Judge, WalkJob};
use swarmjanitor::types::Verdict;

struct Planted;

impl Judge for Planted {
    fn begin(&mut self) {}
    fn ask(&mut self, path: &str) -> Verdict {
        // Longer than one slice of the walk, so a rest falls between two questions.
        std::thread::sleep(Duration::from_millis(60));
        if path.ends_with("/finished") {
            Verdict::Remove("session over".to_string())
        } else {
            Verdict::keep("its owner is alive: a made-up session")
        }
    }
    fn look_print(&mut self) -> Option<String> {
        Some("planted".to_string())
    }
}

fn walk(tag: &str, engine: &str) -> (PathBuf, Vec<String>, String) {
    let (dir, acts, walk, _) = walk_at(tag, engine, None);
    (dir, acts, walk)
}

/// As `walk`, at a memory pressure level, and gives the rests the walk asked for.
fn walk_at(tag: &str, engine: &str, now: Option<i32>) -> (PathBuf, Vec<String>, String, Vec<u128>) {
    let base = std::env::temp_dir().join(format!("sj-walkrm-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let state = base.join("state");
    let scratch = base.join("scratch");
    fs::create_dir_all(&state).unwrap();
    for name in ["finished", "live"] {
        fs::create_dir_all(scratch.join("s").join(name)).unwrap();
        fs::write(scratch.join("s").join(name).join("work.txt"), "planted").unwrap();
    }
    // A repository root to walk, so the walk has a root as the engine's has.
    fs::create_dir_all(base.join("repos/r/.git")).unwrap();
    fs::write(state.join("cache.json"), "{\"format\":4}\n").unwrap();
    fs::write(
        state.join("settings.json"),
        format!("{{\"engine\":\"{engine}\"}}\n"),
    )
    .unwrap();
    let cleaner = Rc::new(RefCell::new(Cleaner::new(
        &state,
        swarmjanitor::log::now_ms(),
    )));
    let mut walking = CleaningJudge::shared(Planted, cleaner.clone());
    walking.size = |_| Some(7);
    let mut waits = Vec::new();
    let mut rest = |d: Duration| waits.push(d.as_millis());
    let mut level = || now;
    let job = WalkJob {
        roots: vec![base.join("repos").to_string_lossy().into_owned()],
        every_turns: 100,
        cache_file: Some(state.join("cache.json")),
        owns_cache: true,
        look: Some(walk_look_spec(&state)),
        rest: &mut rest,
        level: &mut level,
        events: None,
        judge: Some(&mut walking),
        transcripts: None,
        look_rules: None,
        ask: None,
        scratch_root: Some(scratch.to_string_lossy().into_owned()),
        temp_roots: None,
        top_names: None,
    };
    let mut log = Log::new(Vec::new());
    run_with(&mut log, Some(1), Duration::ZERO, Some(job));
    let text = String::from_utf8(log.into_inner()).unwrap();
    let acts = text
        .lines()
        .filter(|l| l.contains("\"act\":{"))
        .map(str::to_string)
        .collect();
    let walk = text
        .lines()
        .find(|l| l.contains("\"event\":\"walk\""))
        .unwrap_or_default()
        .to_string();
    (scratch.join("s"), acts, walk, waits)
}

fn gone(dir: &Path) {
    let _ = fs::remove_dir_all(dir.parent().unwrap().parent().unwrap());
}

#[test]
fn the_walk_removes_the_finished_folder_and_keeps_the_live_one_while_the_setting_names_rust() {
    let (s, acts, walk) = walk("rust", "rust");
    assert!(!s.join("finished").exists(), "{walk}");
    assert!(s.join("live").join("work.txt").exists());
    assert_eq!(acts.len(), 1, "{acts:?}");
    assert!(acts[0].contains("finished"), "{acts:?}");
    assert!(walk.contains("\"keptByJudge\":1"), "{walk}");
    assert!(
        walk.contains("\"keptByReason\":\"its owner is alive [session-scratch]=1\""),
        "{walk}"
    );
    gone(&s);
}

#[test]
fn the_walk_removes_nothing_while_the_setting_names_node() {
    let (s, acts, walk) = walk("node", "node");
    assert!(s.join("finished").exists(), "{walk}");
    assert!(s.join("live").exists());
    assert!(acts.is_empty(), "{acts:?}");
    assert!(
        walk.contains("\"keptByReason\":\"its owner is alive [session-scratch]=1\""),
        "{walk}"
    );
    gone(&s);
}

#[test]
fn the_walk_removes_at_warn_and_at_critical_memory_pressure() {
    for (tag, level, wait) in [("warn", 2, 100), ("critical", 4, 250)] {
        let (s, acts, walk, waits) = walk_at(tag, "rust", Some(level));
        assert!(!s.join("finished").exists(), "{walk}");
        assert!(s.join("live").join("work.txt").exists());
        assert_eq!(acts.len(), 1, "{acts:?}");
        assert!(waits.contains(&wait), "{tag}: {waits:?}");
        gone(&s);
    }
}
