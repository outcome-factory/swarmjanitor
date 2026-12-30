//! The loop's folder removal follows the relief order of `src/relief.mjs` (largest first; a folder on the denied list
//! is only named), reads the free disk of the data volume, lists the folders and processes no rule matched in the day
//! line, and names the agent and session the owner reader gave in the act line's maker. All with planted folders.

use std::fs;
use std::path::{Path, PathBuf};
use swarmjanitor::clean::{Cleaner, CleaningJudge, DAY_MS};
use swarmjanitor::run::{Go, Judge};
use swarmjanitor::types::{Process, Verdict};

struct Planted;

impl Judge for Planted {
    fn begin(&mut self) {}
    fn ask(&mut self, _path: &str) -> Verdict {
        Verdict::Remove("session over".to_string())
    }
}

fn state(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sj-relief-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("settings.json"), "{\"engine\":\"rust\"}\n").unwrap();
    dir
}

fn folder(base: &Path, name: &str, kb: usize) -> String {
    let p = base.join(name);
    fs::create_dir_all(&p).unwrap();
    fs::write(p.join("data.bin"), vec![7u8; kb * 1024]).unwrap();
    p.to_string_lossy().into_owned()
}

fn go(path: &str) -> Go {
    Go {
        path: path.to_string(),
        rule: Some("worktrees".to_string()),
        why: "session over".to_string(),
        judged: swarmjanitor::run::folder_print(path),
        owner: None,
    }
}

#[test]
fn removals_go_largest_first_and_a_denied_folder_is_skipped() {
    let dir = state("order");
    let base = dir.join("scratch");
    let small = folder(&base, "small", 4);
    let big = folder(&base, "big", 400);
    let mid = folder(&base, "mid", 40);
    let denied = folder(&base, "denied-huge", 4000);
    let now = swarmjanitor::log::now_ms();
    fs::write(
        dir.join("denied.json"),
        format!("[[{:?},{}]]\n", denied, now - 1000),
    )
    .unwrap();
    let mut judge = CleaningJudge::new(Planted, Cleaner::new(&dir, now));
    let lines = judge.act_removes(vec![go(&small), go(&big), go(&denied), go(&mid)], now);
    let targets: Vec<&str> = lines
        .iter()
        .map(|l| {
            [&big, &mid, &small, &denied]
                .into_iter()
                .find(|p| l.contains(p.as_str()))
                .map(String::as_str)
                .unwrap()
        })
        .collect();
    assert_eq!(
        targets,
        [big.as_str(), mid.as_str(), small.as_str()],
        "{lines:?}"
    );
    assert!(Path::new(&denied).exists(), "a denied folder stays");
    assert!(!Path::new(&big).exists() && !Path::new(&small).exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_free_disk_of_the_data_volume_is_read() {
    // On a Mac the data volume, elsewhere the root: either holds some free space on a machine that runs the tests.
    assert!(swarmjanitor::sys::free_bytes().is_some_and(|n| n > 0));
    assert_eq!(
        swarmjanitor::sys::free_bytes_of("/no/such/volume/at/all"),
        None
    );
}

#[test]
fn a_hard_linked_folders_bytes_are_corrected_by_the_free_disk_rise() {
    use std::sync::atomic::{AtomicU64, Ordering};
    static READS: AtomicU64 = AtomicU64::new(0);
    fn free() -> Option<u64> {
        // Before the removal 1000 bytes are free, after it 1300: the rise is 300.
        Some(if READS.fetch_add(1, Ordering::SeqCst) == 0 {
            1000
        } else {
            1300
        })
    }
    let dir = state("link");
    let base = dir.join("scratch");
    let linked = folder(&base, "linked", 8);
    fs::hard_link(
        Path::new(&linked).join("data.bin"),
        base.join("outside-link.bin"),
    )
    .unwrap();
    let now = swarmjanitor::log::now_ms();
    let mut c = Cleaner::new(&dir, now).with_free_disk(free, 0);
    let mut check = || Ok(swarmjanitor::act::Check::Go { bytes: None });
    let mut size = |_: &Path| Some(1000u64);
    let judged = swarmjanitor::run::folder_print(&linked);
    let line = c
        .remove(
            &linked,
            judged.as_deref(),
            "worktrees",
            "old",
            &mut check,
            &mut size,
        )
        .unwrap();
    assert!(
        line.contains("\"freedBytes\":300,\"listedBytes\":1000"),
        "{line}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_maker_names_the_agent_and_session_the_owner_reader_gave() {
    let dir = state("maker");
    let base = dir.join("scratch");
    let f = folder(&base, "run-folder", 4);
    let mut c = Cleaner::new(&dir, swarmjanitor::log::now_ms());
    let mut check = || Ok(swarmjanitor::act::Check::Go { bytes: None });
    let mut size = |_: &Path| Some(10u64);
    let judged = swarmjanitor::run::folder_print(&f);
    let line = c
        .remove_named(
            &f,
            judged.as_deref(),
            "worktrees",
            "old",
            Some(("desktop", "sess-1")),
            &mut check,
            &mut size,
        )
        .unwrap();
    assert!(line.contains("\"agent\":\"desktop\""), "{line}");
    assert!(line.contains("\"session\":\"sess-1\""), "{line}");
    assert!(line.contains("\"app\":\"Claude\""), "{line}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_day_line_lists_the_unmatched_folders_and_processes_biggest_first() {
    let dir = state("day");
    let base = dir.join("scratch");
    let small = folder(&base, "u-small", 4);
    let big = folder(&base, "u-big", 200);
    let mut c = Cleaner::new(&dir, 1_000);
    c.note_unmatched_folders(vec![small.clone(), big.clone()]);
    c.begin_unmatched_processes();
    for (pid, mb) in [(11, 5u64), (12, 90)] {
        c.note_unmatched_process(&Process {
            pid,
            footprint_kb: mb * 1024,
            command: format!("/opt/tool{pid}/bin/tool{pid}"),
            ..Process::default()
        });
    }
    let line = c.day_line(1_000 + DAY_MS).unwrap();
    let unmatched = line.split("\"unmatched\":").nth(1).unwrap();
    assert!(
        unmatched.find(&big).unwrap() < unmatched.find(&small).unwrap(),
        "{line}"
    );
    assert!(
        unmatched.find("\"pid\":12").unwrap() < unmatched.find("\"pid\":11").unwrap(),
        "{line}"
    );
    assert!(unmatched.contains("\"rssMb\":90"), "{line}");
    let _ = fs::remove_dir_all(&dir);
}
