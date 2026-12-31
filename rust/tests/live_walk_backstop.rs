//! One loop walk with acts on, the judge built as `main.rs` builds it (`Judging`, the session records of a made-up home),
//! over a planted tree. Folders that changed before the last restart go: a finished session's scratch folder and a
//! folder no owner is known for. A folder changed after the restart and a folder whose session is open stay.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use swarmjanitor::clean::{Cleaner, CleaningJudge};
use swarmjanitor::foldwalk::TempRoots;
use swarmjanitor::log::Log;
use swarmjanitor::lookread::{Judging, SessionPaths};
use swarmjanitor::run::{run_with, walk_look_spec, WalkJob};

fn pause() {
    std::thread::sleep(Duration::from_millis(60));
}

fn record(paths: &SessionPaths, name: &str, cwd: &str, archived: bool) {
    let dir = format!("{}/acct/org", paths.sessions_dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        format!("{dir}/{name}.json"),
        format!("{{\"sessionId\":\"{name}\",\"cwd\":\"{cwd}\",\"isArchived\":{archived}}}"),
    )
    .unwrap();
}

fn plant(dir: &PathBuf) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("work.txt"), "planted").unwrap();
}

#[test]
fn the_live_walk_removes_what_changed_before_the_restart_and_keeps_the_live_items() {
    let base = std::env::temp_dir().join(format!("sj-backstop-it-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let state = base.join("state");
    let home = base.join("home");
    fs::create_dir_all(&state).unwrap();
    fs::create_dir_all(&home).unwrap();
    let paths = SessionPaths::under(home.to_str().unwrap());
    // Linux has no real uid reader: the folders' own owner stands for the user.
    let uid = std::os::unix::fs::MetadataExt::uid(&fs::metadata(&base).unwrap());
    let finished = base.join("scratch/s/finished");
    let alive = base.join("scratch/s/alive");
    let unknown = base.join("code/unknown");
    let late = base.join("code/late");
    for d in [&finished, &alive, &unknown] {
        plant(d);
    }
    record(&paths, "finished", finished.to_str().unwrap(), true);
    record(&paths, "alive", alive.to_str().unwrap(), false);
    fs::create_dir_all(base.join("repos/r/.git")).unwrap();
    fs::write(state.join("cache.json"), "{\"format\":4}\n").unwrap();
    fs::write(state.join("settings.json"), "{\"engine\":\"rust\"}\n").unwrap();
    pause();
    let boot = swarmjanitor::log::now_ms();
    pause();
    plant(&late);

    let cleaner = Rc::new(RefCell::new(Cleaner::new(&state, boot)));
    let judging = Judging::new(paths, None, uid, Some(state.clone()))
        .with_boot_ms(boot)
        .with_no_processes();
    let mut walking = CleaningJudge::shared(judging, cleaner.clone());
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
            user_temp: None,
            shared_temp: None,
            backstop: vec![path("code")],
            uid,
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
    // Each keep reason names the rule that asked it.
    assert!(
        walk.contains("its owner is alive [session-scratch]=1"),
        "{walk}"
    );
    assert!(
        walk.contains(
            "no owner is known, and it changed since the last restart and [no-rule-folder]=1"
        ),
        "{walk}"
    );
    assert!(!finished.exists(), "finished scratch kept: {walk}");
    assert!(!unknown.exists(), "unknown owner kept: {walk}");
    assert!(alive.exists(), "open session removed");
    assert!(late.exists(), "folder changed after the restart removed");
    let _ = fs::remove_dir_all(&base);
}
