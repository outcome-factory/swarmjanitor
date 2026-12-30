//! The loop removes the folders its judge lets go, through the act of `act.rs`, and keeps what the Node engine keeps:
//! one `act` log line for each, the freed bytes, and the day's sums in `report.json`. The same tree is cleaned by
//! `test/clean-parity.test.mjs` with the Node engine, and both must give `fixtures/clean-expected.json`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use swarmjanitor::clean::{Cleaner, CleaningJudge};
use swarmjanitor::json::{self, Json};
use swarmjanitor::log::Log;
use swarmjanitor::run::{run_with, Judge, LookSpec, WalkJob};
use swarmjanitor::types::Verdict;

/// The planted names: the bytes the size list gives each folder that goes.
pub const SIZES: [(&str, u64); 3] = [("g0", 1000), ("g1", 2000), ("g2", 3000)];

fn size_of(path: &Path) -> Option<u64> {
    let name = path.file_name()?.to_str()?;
    SIZES.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}

/// Six linked worktrees `g0`..`g5` of six repositories, each holding one file.
fn tree(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sj-clean-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for g in 0..6 {
        let admin = root.join(format!("m{g}/.git/worktrees/w"));
        fs::create_dir_all(&admin).unwrap();
        fs::write(
            admin.join("gitdir"),
            format!("{}/g{g}/.git\n", root.display()),
        )
        .unwrap();
        fs::create_dir_all(root.join(format!("g{g}"))).unwrap();
        fs::write(root.join(format!("g{g}/work.txt")), "planted").unwrap();
    }
    root
}

/// What each folder's judge says: g0 to g2 may go; g3 is in use and g4 is on the keep list; g5 may go at first,
/// then the fresh check finds it in use.
struct Planted {
    asked: Vec<String>,
}

impl Judge for Planted {
    fn begin(&mut self) {}
    fn ask(&mut self, path: &str) -> Verdict {
        let name = path.rsplit('/').next().unwrap_or("").to_string();
        let again = self.asked.contains(&path.to_string());
        self.asked.push(path.to_string());
        match name.as_str() {
            "g0" | "g1" | "g2" => Verdict::Remove("finished".to_string()),
            "g3" => Verdict::keep("kept: in use"),
            "g4" => Verdict::keep("kept: on the keep list"),
            "g5" if !again => Verdict::Remove("finished".to_string()),
            "g5" => Verdict::keep("kept: in use"),
            _ => Verdict::keep("kept: not a candidate"),
        }
    }
    fn look_print(&mut self) -> Option<String> {
        Some("planted".to_string())
    }
}

fn run_loop(tag: &str, engine: &str) -> (PathBuf, PathBuf, Vec<String>) {
    let root = tree(tag);
    let state = std::env::temp_dir().join(format!("sj-clean-{tag}-state-{}", std::process::id()));
    let _ = fs::remove_dir_all(&state);
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("cache.json"), "{\"format\":4}\n").unwrap();
    fs::write(
        state.join("settings.json"),
        format!("{{\"engine\":\"{engine}\"}}\n"),
    )
    .unwrap();
    let mut judge = CleaningJudge::new(
        Planted { asked: Vec::new() },
        Cleaner::new(&state, swarmjanitor::log::now_ms()),
    );
    judge.size = size_of;
    let (mut hot, mut rest, mut level) = (|| false, || (), || None);
    let job = WalkJob {
        roots: vec![root.to_string_lossy().into_owned()],
        every_turns: 100,
        cache_file: Some(state.join("cache.json")),
        hot: &mut hot,
        rest: &mut rest,
        level: &mut level,
        events: None,
        look: Some(LookSpec {
            print: "planted".into(),
            low: false,
        }),
        owns_cache: true,
        judge: Some(&mut judge),
        transcripts: None,
        look_rules: None,
        ask: None,
        scratch_root: None,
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
    (root, state, acts)
}

/// The act lines without their time, the root named `<root>`, in the shape of the fixture.
fn normal(root: &Path, line: &str) -> Json {
    let text = line.replace(root.to_str().unwrap(), "<root>");
    let Some(Json::Obj(mut members)) = json::parse(&text) else {
        panic!("not an object: {text}");
    };
    members.retain(|(k, _)| k != "at");
    members.into_iter().find(|(k, _)| k == "act").unwrap().1
}

fn fixture() -> Json {
    let text = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/clean-expected.json"),
    )
    .unwrap();
    json::parse(&text).unwrap()
}

#[test]
fn the_loop_removes_what_the_judge_lets_go_and_keeps_node_s_lines_and_sums() {
    let (root, state, acts) = run_loop("parity", "rust");
    let want = fixture();
    let mut left: Vec<String> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with('g'))
        .collect();
    left.sort();
    let names = |k: &str| -> Vec<String> {
        want.get(k)
            .unwrap()
            .arr()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(left, names("left"));
    // The walk finds the folders in no set order: the lines are compared by their target.
    let mut lines: Vec<Json> = acts.iter().map(|l| normal(&root, l)).collect();
    lines.sort_by_key(|l| {
        l.get("target")
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_string()
    });
    assert_eq!(&Json::Arr(lines), want.get("acts").unwrap());
    // The day's sums, as `report.json` keeps them.
    let report = json::parse(&fs::read_to_string(state.join("report.json")).unwrap()).unwrap();
    assert_eq!(report.get("acts").unwrap(), want.get("day").unwrap());
    assert!(report.get("dayFrom").and_then(Json::as_int).unwrap() > 1_000);
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&state);
}

#[test]
fn a_folder_in_use_or_on_the_keep_list_is_not_removed() {
    let (root, state, acts) = run_loop("keeps", "rust");
    for kept in ["g3", "g4", "g5"] {
        assert!(
            root.join(kept).join("work.txt").exists(),
            "{kept} was removed"
        );
    }
    // g3 and g4 were kept by the judge: no act. g5 passed the judge and was kept by the fresh check: a refused line.
    assert!(acts
        .iter()
        .all(|l| !l.contains("/g3") && !l.contains("/g4")));
    assert!(acts
        .iter()
        .any(|l| l.contains("/g5") && l.contains("\"done\":false") && l.contains("in use")));
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&state);
}

#[test]
fn with_the_setting_at_node_nothing_is_removed_and_nothing_is_logged() {
    let (root, state, acts) = run_loop("node", "node");
    for g in 0..6 {
        assert!(root.join(format!("g{g}/work.txt")).exists());
    }
    assert!(acts.is_empty(), "{acts:?}");
    assert!(!state.join("report.json").exists());
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&state);
}

fn cleaner_state(tag: &str) -> PathBuf {
    let state = std::env::temp_dir().join(format!("sj-clean-{tag}-state-{}", std::process::id()));
    let _ = fs::remove_dir_all(&state);
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("settings.json"), "{\"engine\":\"rust\"}\n").unwrap();
    state
}

fn clone_tree(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sj-clean-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("a.code_sign_clone")).unwrap();
    fs::write(root.join("a.code_sign_clone/f"), "x").unwrap();
    fs::create_dir_all(root.join("plain")).unwrap();
    fs::write(root.join("plain/f"), "x").unwrap();
    root
}

fn free_reads() -> fn() -> Option<u64> {
    use std::sync::atomic::{AtomicBool, Ordering};
    static AFTER: AtomicBool = AtomicBool::new(false);
    // The first read is before the removal, the second after it: the disk got back 300 bytes.
    fn read() -> Option<u64> {
        Some(if AFTER.fetch_xor(true, Ordering::SeqCst) {
            5_300
        } else {
            5_000
        })
    }
    read
}

#[test]
fn a_cloned_folders_bytes_are_what_the_free_disk_rose_by_and_never_more_than_listed() {
    let root = clone_tree("clone");
    let state = cleaner_state("clone");
    let mut c = Cleaner::new(&state, 1_000).with_free_disk(free_reads(), 0);
    let path = root
        .join("a.code_sign_clone")
        .to_string_lossy()
        .into_owned();
    let mut check = || Ok(swarmjanitor::act::Check::Go { bytes: None });
    let mut size = |_: &Path| Some(1000u64);
    let judged = swarmjanitor::run::folder_print(&path);
    let line = c
        .remove(
            &path,
            judged.as_deref(),
            "chrome-copies",
            "old",
            &mut check,
            &mut size,
        )
        .unwrap();
    assert!(
        line.contains("\"freedBytes\":300,\"listedBytes\":1000"),
        "{line}"
    );
    assert_eq!(c.sums()[0].1.freed_bytes, 300);
    // A plain folder is counted as listed: no free-disk read, no listedBytes.
    let plain = root.join("plain").to_string_lossy().into_owned();
    let judged = swarmjanitor::run::folder_print(&plain);
    let line = c
        .remove(
            &plain,
            judged.as_deref(),
            "worktrees",
            "old",
            &mut check,
            &mut size,
        )
        .unwrap();
    assert!(line.contains("\"freedBytes\":1000}"), "{line}");
    assert!(!line.contains("listedBytes"));
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&state);
}

#[test]
fn the_day_line_comes_after_24_hours_with_the_sums_and_starts_a_new_day() {
    let root = clone_tree("day");
    let state = cleaner_state("day");
    let mut c = Cleaner::new(&state, 1_000);
    let mut check = || Ok(swarmjanitor::act::Check::Go { bytes: None });
    let mut size = |_: &Path| Some(1000u64);
    let plain = root.join("plain").to_string_lossy().into_owned();
    let judged = swarmjanitor::run::folder_print(&plain);
    c.remove(
        &plain,
        judged.as_deref(),
        "worktrees",
        "old",
        &mut check,
        &mut size,
    )
    .unwrap();
    assert!(c.day_line(1_000 + 86_399_999).is_none());
    let line = c.day_line(1_000 + 86_400_000).unwrap();
    assert_eq!(
        line,
        "{\"day\":{\"from\":\"1970-01-01T00:00:01.000Z\",\"to\":\"1970-01-02T00:00:01.000Z\",\"acts\":{\"worktrees\":{\"count\":1,\"freedBytes\":1000,\"freedMb\":0,\"unknownBytes\":0}},\"unknownShare\":0,\"unmatched\":{\"folders\":[],\"processes\":[]}}}"
    );
    assert!(c.sums().is_empty());
    assert!(c.day_line(2_000 + 86_400_000).is_none());
    let report = json::parse(&fs::read_to_string(state.join("report.json")).unwrap()).unwrap();
    assert_eq!(
        report.get("dayFrom").and_then(Json::as_int),
        Some(86_401_000)
    );
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&state);
}
