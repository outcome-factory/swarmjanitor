//! One loop walk with acts on (the walk as `main.rs` wires it) over a folder that holds one finished and one live item
//! for each of four folder rules: session-scratch, temp-entries, private-tmp-folders and no-rule-folder. Each finished
//! item is removed with an act line that names its rule; each live item stays. The judge's answers are planted by the
//! folder's name: a Linux run cannot read processes, and the checks of each rule have their own tests.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use swarmjanitor::clean::{Cleaner, CleaningJudge};
use swarmjanitor::foldwalk::TempRoots;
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
}

const PLACES: [(&str, &str); 4] = [
    ("scratch/s", "session-scratch"),
    ("temp", "temp-entries"),
    ("shared", "private-tmp-folders"),
    ("code", "no-rule-folder"),
];

#[test]
fn the_walk_removes_each_finished_folder_of_four_rules_and_keeps_each_live_one() {
    let base = std::env::temp_dir().join(format!("sj-foldwalk-it-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let base = {
        fs::create_dir_all(&base).unwrap();
        base.canonicalize().unwrap()
    };
    let state = base.join("state");
    fs::create_dir_all(&state).unwrap();
    for (place, _) in PLACES {
        for name in ["finished", "live"] {
            let dir = base.join(place).join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("work.txt"), "planted").unwrap();
        }
    }
    fs::create_dir_all(base.join("repos/r/.git")).unwrap();
    fs::write(state.join("cache.json"), "{\"format\":4}\n").unwrap();
    fs::write(state.join("settings.json"), "{\"engine\":\"rust\"}\n").unwrap();
    let cleaner = Rc::new(RefCell::new(Cleaner::new(
        &state,
        swarmjanitor::log::now_ms(),
    )));
    let mut walking = CleaningJudge::shared(Planted, cleaner.clone());
    walking.size = |_| Some(7);
    let (mut rest, mut level) = (|_: Duration| (), || None);
    let path = |p: &str| base.join(p).to_string_lossy().into_owned();
    let job = WalkJob {
        roots: vec![path("repos")],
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
        scratch_root: Some(path("scratch")),
        temp_roots: Some(TempRoots {
            scratch_root: None,
            user_temp: Some(path("temp")),
            shared_temp: Some(path("shared")),
            backstop: vec![path("code")],
            uid: swarmjanitor::current_uid(),
            skip: Vec::new(),
            user_temp_ok: |_| true,
            shared_temp_ok: |_| true,
            next: 0,
        }),
        top_names: None,
    };
    let mut log = Log::new(Vec::new());
    run_with(&mut log, Some(1), Duration::ZERO, Some(job));
    let text = String::from_utf8(log.into_inner()).unwrap();
    let walk = text
        .lines()
        .find(|l| l.contains("\"event\":\"walk\""))
        .unwrap_or_default();
    let acts: Vec<&str> = text.lines().filter(|l| l.contains("\"act\":{")).collect();
    let gone = |p: &str| !PathBuf::from(&base).join(p).exists();
    for (place, rule) in PLACES {
        assert!(gone(&format!("{place}/finished")), "{rule} kept: {walk}");
        assert!(!gone(&format!("{place}/live")), "{rule} removed live");
        assert!(
            acts.iter()
                .any(|a| a.contains(&format!("\"rule\":\"{rule}\""))),
            "{rule} has no act line: {acts:?}"
        );
    }
    assert_eq!(acts.len(), 4, "{acts:?}");
    assert!(walk.contains("\"wouldRemove\":4"), "{walk}");
    let _ = fs::remove_dir_all(&base);
}
