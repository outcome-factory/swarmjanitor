//! Every action Virama took works in the Rust loop: the drill plants each one and runs the loop, and the loop's source
//! calls each piece (an action whose caller is taken out of the loop fails here).

use swarmjanitor::chk_virama;
use swarmjanitor::virama::ACTIONS;

#[test]
fn the_drill_reaches_all_eleven_actions_through_the_loop() {
    assert_eq!(ACTIONS.len(), 11);
    let missing = chk_virama::drill();
    assert!(missing.is_empty(), "no caller in the loop for: {missing:?}");
}

#[test]
fn the_reading_line_names_what_the_loop_did_not_reach() {
    let ok = chk_virama::reading_line(0, &[]);
    assert!(ok.contains("\"check\":\"virama-parity\"") && ok.contains("\"ok\":true"));
    let bad = chk_virama::reading_line(0, &["run-cap"]);
    assert!(bad.contains("\"ok\":false") && bad.contains("\"run-cap\""));
}

#[test]
fn the_loop_calls_each_piece_of_the_actions() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let read = |f: &str| {
        let t = std::fs::read_to_string(src.join(f)).unwrap();
        t.split("#[cfg(test)]").next().unwrap().to_string()
    };
    let run = read("run.rs");
    for call in [
        ".act_process(",
        ".judge_processes_with(",
        ".quit_listed_apps(",
        ".cap_check(",
        ".cap_runs(",
        "Action::HotReport",
        "Action::MemorySpellReport",
    ] {
        assert!(run.contains(call), "run.rs no longer calls {call}");
    }
    let clean = read("clean.rs");
    for call in [
        "note_act(act, rule)",
        "Action::QuitListedApps",
        "Action::RunCap",
    ] {
        assert!(clean.contains(call), "clean.rs no longer notes {call}");
    }
}
