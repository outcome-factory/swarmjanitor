//! The score check and the space-view check in Rust (`chk_scores.rs`) against the Node code: each fixture folder under
//! `fixtures/chk_scores/` was run once through `scoreHour` or `spaceHour` of the Node engine at `NOW`, and its
//! `expected.jsonl` holds the lines Node wrote (`numbers.json` the app's and the script's numbers). Plus the cases of
//! test/score-check.test.mjs and test/space-check.test.mjs: empty data, broken lines, the hourly skip, refused hours.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use swarmjanitor::chk_scores::{
    app_log, du_bytes, run, score_check, script_log, space_check, space_readings, Numbers, Reading,
    CASES,
};
use swarmjanitor::json::{parse, Json};

/// 2026-12-24T12:00:30.500Z: not on a minute, so the minute floor of the window is used.
const NOW: i64 = 1_798_113_630_500;
const MIN: i64 = 60_000;
const HOUR: i64 = 60 * MIN;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/chk_scores")
        .join(name)
}

/// A fresh temporary copy of a fixture folder, without the expected files.
fn copy(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "chk-scores-{}-{}-{name}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for e in std::fs::read_dir(fixture(name)).unwrap() {
        let p = e.unwrap().path();
        let f = p.file_name().unwrap().to_str().unwrap().to_string();
        if f != "expected.jsonl" && f != "numbers.json" {
            std::fs::copy(&p, dir.join(f)).unwrap();
        }
    }
    dir
}

fn expected(name: &str) -> Vec<String> {
    std::fs::read_to_string(fixture(name).join("expected.jsonl"))
        .unwrap()
        .lines()
        .map(|l| format!("{l}\n"))
        .collect()
}

fn results(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("results.jsonl")).unwrap_or_default()
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

/// Runs `run` on a copy and checks each written line against Node's, and that only those lines were added.
fn parity(name: &str, what: &str) {
    let dir = copy(name);
    let before = results(&dir);
    let lines = run(&dir, NOW, &args(&[what]));
    let want = expected(name);
    assert_eq!(lines.len(), want.len(), "{name}: line count");
    for (got, want) in lines.iter().zip(&want) {
        assert_eq!(got, want, "{name}");
    }
    assert_eq!(results(&dir), format!("{before}{}", want.concat()));
}

fn node_numbers(name: &str) -> (Numbers, Numbers) {
    let j = parse(&std::fs::read_to_string(fixture(name).join("numbers.json")).unwrap()).unwrap();
    let side = |k: &str| {
        let mut out: Numbers = [None; 11];
        for (i, v) in j.get(k).unwrap().arr().iter().enumerate() {
            out[i] = v.as_f64();
        }
        out
    };
    (side("app"), side("script"))
}

/// The app's and the script's numbers equal the ones Node worked out on the same folder.
fn same_numbers(name: &str) {
    let r = score_check(&copy(name), 24.0, NOW).unwrap();
    let (app, script) = node_numbers(name);
    for (i, c) in CASES.iter().enumerate() {
        assert_eq!(r.app[i], app[i], "{name} app {c}");
        assert_eq!(r.script[i], script[i], "{name} script {c}");
    }
}

#[test]
fn score_lines_match_node_on_an_hour_of_both_logs_and_a_walk() {
    parity("scores", "scores");
    same_numbers("scores");
}

#[test]
fn score_lines_match_node_when_the_log_is_out_of_order_and_the_two_sides_differ() {
    parity("scores-order", "scores");
    same_numbers("scores-order");
}

#[test]
fn score_lines_match_node_on_an_empty_folder_every_number_both_empty() {
    parity("scores-empty", "scores");
    same_numbers("scores-empty");
}

#[test]
fn space_lines_match_node_on_a_walk_whose_folders_are_gone() {
    parity("space", "space");
}

#[test]
fn space_lines_match_node_on_an_empty_folder() {
    parity("space-empty", "space");
}

#[test]
fn score_hour_skips_under_an_hour_and_writes_a_fresh_set_after() {
    let dir = copy("scores");
    assert_eq!(run(&dir, NOW, &args(&["scores"])).len(), 11);
    assert!(run(&dir, NOW + 59 * MIN, &args(&["scores"])).is_empty());
    assert_eq!(run(&dir, NOW + HOUR, &args(&["scores"])).len(), 11);
    let n = results(&dir)
        .lines()
        .filter(|l| l.contains("\"check\":\"score\""))
        .count();
    // One older score line is in the fixture.
    assert_eq!(n, 23);
}

#[test]
fn space_hour_skips_under_an_hour_and_writes_a_fresh_set_after() {
    let dir = copy("space-empty");
    assert_eq!(run(&dir, NOW, &args(&["space"])).len(), 3);
    assert!(run(&dir, NOW + 59 * MIN, &args(&["space"])).is_empty());
    assert_eq!(run(&dir, NOW + 61 * MIN, &args(&["space"])).len(), 3);
    assert_eq!(results(&dir).lines().count(), 6);
    // By hand it is never skipped.
    assert_eq!(
        run(&dir, NOW + 62 * MIN, &args(&["space", "--now"])).len(),
        3
    );
}

#[test]
fn hours_by_hand_are_never_skipped_and_a_value_that_is_no_window_is_refused() {
    let dir = copy("scores");
    assert_eq!(run(&dir, NOW, &args(&["scores", "--hours", "6"])).len(), 11);
    assert_eq!(run(&dir, NOW, &args(&["scores", "--hours", "6"])).len(), 11);
    let before = results(&dir);
    assert!(run(&dir, NOW, &args(&["scores", "--hours", "5"])).is_empty());
    assert!(run(&dir, NOW, &args(&["scores", "--hours", "six"])).is_empty());
    assert!(run(&dir, NOW, &args(&["other"])).is_empty());
    assert_eq!(results(&dir), before);
}

#[test]
fn a_null_line_a_bare_number_and_an_array_in_the_logs_are_skipped_like_a_broken_line() {
    let dir = copy("scores");
    let want = score_check(&dir, 24.0, NOW).unwrap();
    for f in ["engine.log", "rust.log"] {
        let mut text = std::fs::read_to_string(dir.join(f)).unwrap();
        text.push_str("null\n7\n[1]\n\"x\"\n{\"at\":\n");
        std::fs::write(dir.join(f), text).unwrap();
    }
    let got = score_check(&dir, 24.0, NOW).unwrap();
    assert_eq!(got.app, want.app);
    assert_eq!(got.script, want.script);
}

#[test]
fn left_alone_is_an_estimate_on_both_sides_while_a_left_alone_folder_is_unsized() {
    let dir = copy("scores");
    let text = std::fs::read_to_string(dir.join("status.json")).unwrap();
    std::fs::write(
        dir.join("status.json"),
        text.replacen("\"kept\":3}", "\"kept\":5}", 1),
    )
    .unwrap();
    let r = score_check(&dir, 24.0, NOW).unwrap();
    // Some folders sized: the mean of the sized times the folders found, the same on both sides.
    assert!(r.app[3].is_some_and(|gb| gb > 0.0));
    assert_eq!(r.app[3], r.script[3]);
    assert!(r.lines[3].contains("\"ok\":true"));
}

#[test]
fn a_status_that_node_throws_on_writes_nothing() {
    for bad in [
        r#"{"at":"2026-12-24T11:50:00.000Z","rows":[null]}"#,
        r#"{"at":"2026-12-24T11:50:00.000Z","rows":{"a":1}}"#,
    ] {
        let dir = copy("scores");
        std::fs::write(dir.join("status.json"), bad).unwrap();
        let before = results(&dir);
        assert!(run(&dir, NOW, &args(&["scores"])).is_empty());
        assert_eq!(results(&dir), before);
    }
    let dir = copy("space-empty");
    std::fs::write(dir.join("status.json"), r#"{"rows":[null]}"#).unwrap();
    assert!(run(&dir, NOW, &args(&["space"])).is_empty());
    assert_eq!(results(&dir), "");
    // Not JSON is no status: lines still, all empty.
    std::fs::write(dir.join("status.json"), "{").unwrap();
    assert_eq!(run(&dir, NOW, &args(&["space"])), expected("space-empty"));
}

#[test]
fn the_app_reads_the_node_log_as_written_and_the_script_by_time() {
    let dir = copy("scores-order");
    let time = |l: &Json| l.get("at").and_then(Json::as_str).unwrap().to_string();
    let app: Vec<String> = app_log(&dir).iter().map(time).collect();
    let script: Vec<String> = script_log(&dir).iter().map(time).collect();
    assert_ne!(app, script);
    let mut sorted = app.clone();
    sorted.sort();
    assert_eq!(script, sorted);
}

// ---- the space readings, with a fake measure (test/space-check.test.mjs) ----

fn row(agent: Option<&str>, session: Option<&str>, path: &str, bytes: u64) -> String {
    let q = |v: Option<&str>| v.map_or("null".to_string(), |s| format!("\"{s}\""));
    format!(
        r#"{{"agent":{},"session":{},"kind":"worktrees","counts":{{"clearable":0,"backstop":0,"never":0,"kept":1}},"sized":{{"clearable":0,"backstop":0,"never":0,"kept":1}},"bytes":{{"clearable":0,"backstop":0,"never":0,"kept":{bytes}}},"clearable":[],"backstop":[],"never":[],"kept":["{path}"]}}"#,
        q(agent),
        q(session)
    )
}

fn readings(rows: &[String], measure: &dyn Fn(&str) -> Option<f64>) -> Vec<Reading> {
    let status = parse(&format!("{{\"rows\":[{}]}}", rows.join(","))).unwrap();
    space_readings(Some(&status), &mut |p| measure(p), &mut |_, _| false, NOW).unwrap()
}

fn sizes(p: &str) -> Option<f64> {
    match p {
        "/a/one" => Some(600.0),
        "/a/two" => Some(400.0),
        _ => None,
    }
}

#[test]
fn a_view_that_agrees_and_knows_its_owners_is_ok() {
    let rows = [
        row(Some("desktop"), Some("s1"), "/a/one", 600),
        row(Some("board"), Some("s2"), "/a/two", 400),
    ];
    for r in readings(&rows, &sizes) {
        assert_eq!((r.ok, r.unknown_pct), (true, 0.0), "{}", r.case);
    }
}

#[test]
fn a_view_more_than_5_percent_off_the_measure_is_not_ok() {
    let rows = [
        row(Some("desktop"), Some("s1"), "/a/one", 600),
        row(Some("board"), Some("s2"), "/a/two", 300),
    ];
    assert!(readings(&rows, &sizes).iter().all(|r| !r.ok));
}

#[test]
fn a_view_with_more_than_10_percent_unknown_is_not_ok_and_only_that_case_shows_it() {
    let rows = [
        row(None, Some("s1"), "/a/one", 600),
        row(Some("board"), None, "/a/two", 400),
    ];
    let r = readings(&rows, &sizes);
    assert_eq!((r[0].ok, r[0].unknown_pct), (false, 60.0));
    assert_eq!((r[1].ok, r[1].unknown_pct), (false, 40.0));
    assert_eq!((r[2].ok, r[2].unknown_pct), (true, 0.0));
}

#[test]
fn a_nested_folder_is_measured_once_and_an_unreadable_one_fails_the_view() {
    let rows = [
        row(Some("a"), Some("s"), "/a/one", 600),
        row(Some("a"), Some("s2"), "/a/one/inner", 0),
    ];
    let outer = |p: &str| Some(if p == "/a/one" { 600.0 } else { 999.0 });
    assert!(readings(&rows, &outer)[0].ok);
    assert!(!readings(&rows, &|_| None)[0].ok);
}

#[test]
fn a_folder_gone_at_measure_time_leaves_both_sums() {
    let rows = [
        row(Some("a"), Some("s1"), "/s/sess-1", 400),
        row(Some("a"), Some("s2"), "/s/sess-2", 500),
    ];
    let r = readings(&rows, &|p| {
        Some(if p.ends_with("sess-2") { 0.0 } else { 400.0 })
    });
    assert!(r[2].ok);
    assert_eq!((r[0].view_bytes, r[0].measured_bytes), (400.0, 400.0));
}

fn grown_status() -> Json {
    parse(&format!(
        "{{\"at\":\"2026-12-31T05:00:00Z\",\"rows\":[{},{}]}}",
        row(Some("desktop"), Some("s1"), "/a/one", 600),
        row(Some("board"), Some("s2"), "/a/two", 400)
    ))
    .unwrap()
}

#[test]
fn a_folder_that_grows_between_the_walk_and_the_measure_leaves_the_comparison() {
    let status = grown_status();
    let grown = |p: &str| Some(if p == "/a/one" { 5000.0 } else { 400.0 });
    let r = space_readings(
        Some(&status),
        &mut |p| grown(p),
        &mut |p, _| p == "/a/one",
        NOW,
    )
    .unwrap();
    assert!(r.iter().all(|r| r.ok));
    // The same growth with no change seen is a wrong size and fails.
    let r = space_readings(Some(&status), &mut |p| grown(p), &mut |_, _| false, NOW).unwrap();
    assert!(r.iter().all(|r| !r.ok));
}

#[test]
fn a_failed_check_logs_the_view_both_sizes_and_both_times_and_no_path() {
    let dir = copy("space-empty");
    let status = format!(
        "{{\"at\":\"2026-12-31T05:00:00Z\",\"rows\":[{}]}}",
        row(Some("desktop"), Some("s1"), "/a/one", 600)
    );
    std::fs::write(dir.join("status.json"), status).unwrap();
    let at = 1_798_693_800_000; // 2026-12-31T05:10:00Z
    space_check(&dir, at, &mut |_| Some(5000.0), &mut |_, _| false).unwrap();
    let log = std::fs::read_to_string(dir.join("space-check.log")).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(
        lines[0],
        "{\"view\":\"agent\",\"viewBytes\":600,\"measuredBytes\":5000,\"viewAt\":\"2026-12-31T05:00:00.000Z\",\"measuredAt\":\"2026-12-31T05:10:00.000Z\",\"unknownPct\":0}"
    );
    assert!(!log.contains("/a/"));
}

#[test]
fn the_readings_fail_when_11_percent_of_the_bytes_have_no_agent() {
    let rows = [
        row(Some("claude"), Some("s1"), "/s/one", 890),
        row(None, None, "/x/unruled", 110),
    ];
    let r = readings(&rows, &|p| Some(if p == "/s/one" { 890.0 } else { 110.0 }));
    assert_eq!((r[0].unknown_pct, r[0].ok, r[1].ok), (11.0, false, false));
}

#[test]
fn du_reads_a_real_folder_and_a_missing_one_as_zero() {
    let dir = copy("space-empty");
    std::fs::write(dir.join("data.bin"), vec![7u8; 64 * 1024]).unwrap();
    let b = du_bytes(dir.to_str().unwrap()).unwrap();
    assert!(b >= 64.0 * 1024.0, "{b}");
    assert_eq!(du_bytes(dir.join("gone").to_str().unwrap()), Some(0.0));
    assert_eq!(
        du_bytes(dir.join("data.bin/under").to_str().unwrap()),
        Some(0.0)
    );
}

#[test]
fn a_line_holds_only_the_fields_of_its_check_and_no_path() {
    let dir = copy("space");
    for l in run(&dir, NOW, &args(&["space"])) {
        assert!(!l.contains('/'), "{l}");
        let j = parse(&l).unwrap();
        let keys: Vec<&str> = match &j {
            Json::Obj(o) => o.iter().map(|(k, _)| k.as_str()).collect(),
            _ => vec![],
        };
        assert_eq!(keys, ["at", "check", "case", "ok", "unknownPct"]);
    }
}
