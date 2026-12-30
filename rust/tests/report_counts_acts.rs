//! The report counts the acts the Cleaner does: a folder removed through the Cleaner shows `acts` at 1. This file has
//! one test, so no other test in its process adds to the process-wide counter.

use std::fs;
use swarmjanitor::clean::{Cleaner, CleaningJudge};
use swarmjanitor::run::{Go, Judge};
use swarmjanitor::types::Verdict;

struct Planted;

impl Judge for Planted {
    fn begin(&mut self) {}
    fn ask(&mut self, _path: &str) -> Verdict {
        Verdict::Remove("session over".to_string())
    }
}

#[test]
fn a_folder_removed_through_the_cleaner_shows_in_the_report_as_one_act() {
    let dir = std::env::temp_dir().join(format!("sj-report-acts-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("settings.json"), "{\"engine\":\"rust\"}\n").unwrap();
    let target = dir.join("scratch").join("old");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("data.bin"), vec![7u8; 4096]).unwrap();
    let path = target.to_string_lossy().into_owned();
    let now = swarmjanitor::log::now_ms();

    let file = dir.join("rust-report.json");
    swarmjanitor::report::Report::default().write(&file, now);
    assert!(fs::read_to_string(&file).unwrap().contains("\"acts\":0"));

    let go = Go {
        path: path.clone(),
        rule: Some("worktrees".to_string()),
        why: "session over".to_string(),
        judged: swarmjanitor::run::folder_print(&path),
        owner: None,
    };
    let mut judge = CleaningJudge::new(Planted, Cleaner::new(&dir, now));
    judge.act_removes(vec![go], now);
    assert!(!target.exists(), "the folder is removed");

    swarmjanitor::report::Report::default().write(&file, now + 1);
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("\"acts\":1"), "{text}");
    let _ = fs::remove_dir_all(&dir);
}
