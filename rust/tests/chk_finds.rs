//! The `help` and `finds-finished` checks in Rust give the lines of the Node checks (`src/help-check.mjs`,
//! `ops/finds-finished.mjs`) on the same saved data: `fixtures/chk_finds/settings` is a made-up settings folder, and
//! `expected.jsonl` and `values.jsonl` are what Node wrote and worked out on it at a fixed time.

use std::fs;
use std::path::{Path, PathBuf};
use swarmjanitor::chk_finds::{
    compare_help, disk_full_at, finds_finished, finds_finished_config, finds_finished_plist,
    is_checkout, run, scheduled, Config, Outcome, Status, Val, HELP_CASES, LOCK, MAX_RUN_MS,
};
use swarmjanitor::json::{self, Json};

/// 2026-12-24T12:30:00.000Z, the `now` the Node run used.
const NOW: i64 = 1_798_115_400_000;
const HOUR: i64 = 3_600_000;
const GB: f64 = 1e9;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/chk_finds")
}

fn fresh(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sj-chk-finds-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn copy_settings(name: &str) -> PathBuf {
    let d = fresh(name);
    for e in fs::read_dir(fixture().join("settings")).unwrap() {
        let e = e.unwrap();
        fs::copy(e.path(), d.join(e.file_name())).unwrap();
    }
    d
}

fn results(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("results.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

fn rules(names: &[&str]) -> Vec<String> {
    args(names)
}

/// A value as JSON text, the way Node wrote it into values.jsonl.
fn val_json(v: &Option<Val>) -> Json {
    match v {
        None => Json::Null,
        Some(Val::Num(n)) => Json::Num(*n),
        Some(Val::Text(t)) => Json::Str(t.clone()),
    }
}

#[test]
fn chk_finds_parity_every_line_equals_the_node_line() {
    let dir = copy_settings("parity");
    let before = results(&dir).len();
    let mut written = run(&dir, NOW, &args(&["help"]));
    written.extend(run(&dir, NOW + HOUR, &args(&["help", "--window", "1w"])));
    let mut clock = || NOW + 2 * HOUR;
    let mut check = |rule: &str| {
        if rule == "d" {
            return Err("planting failed".to_string());
        }
        Ok(Outcome {
            finished_acted: rule != "c",
            keep_stays: rule != "b",
        })
    };
    let f = finds_finished(
        &dir,
        "node",
        &rules(&["a", "b", "c", "d"]),
        100,
        &mut check,
        &mut clock,
        None,
    )
    .unwrap();
    written.push(f.line.clone());
    assert_eq!(
        f.by_kind,
        vec![("c".to_string(), 25), ("d".to_string(), 25)]
    );
    assert!(!f.ok);

    let expected: Vec<String> = fs::read_to_string(fixture().join("expected.jsonl"))
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    let got: Vec<String> = written.iter().map(|l| l.trim_end().to_string()).collect();
    assert!(written.iter().all(|l| l.ends_with('\n')));
    assert_eq!(got, expected);
    assert_eq!(results(&dir)[before..], expected[..]);
}

#[test]
fn chk_finds_parity_each_number_equals_the_node_number() {
    let dir = fixture().join("settings");
    let text = fs::read_to_string(fixture().join("values.jsonl")).unwrap();
    let mut n = 0;
    for (window, now) in [("6h", NOW), ("1w", NOW + HOUR), ("1mo", NOW)] {
        let got = compare_help(&dir, now, window).unwrap();
        let want: Vec<Json> = text
            .lines()
            .filter_map(json::parse)
            .filter(|v| v.get("window").and_then(Json::as_str) == Some(window))
            .collect();
        assert_eq!(got.len(), want.len());
        for (g, w) in got.iter().zip(&want) {
            assert_eq!(Some(g.case), w.get("case").and_then(Json::as_str));
            assert_eq!(
                &val_json(&g.plain),
                w.get("plain").unwrap(),
                "{window} {}",
                g.case
            );
            assert_eq!(
                &val_json(&g.panel),
                w.get("panel").unwrap(),
                "{window} {}",
                g.case
            );
            n += 1;
        }
    }
    assert_eq!(n, 15);
}

#[test]
fn help_writes_nothing_twice_in_one_hour_and_five_lines_the_next() {
    let dir = copy_settings("hour");
    assert_eq!(run(&dir, NOW, &args(&["help"])).len(), 5);
    assert!(run(&dir, NOW + 600_000, &args(&["help"])).is_empty());
    assert_eq!(run(&dir, NOW + HOUR, &args(&["help"])).len(), 5);
    let help = results(&dir)
        .iter()
        .filter(|l| l.contains("\"check\":\"help\""))
        .count();
    // The fixture holds one help line of the hour before.
    assert_eq!(help, 11);
}

#[test]
fn help_on_a_folder_with_no_log_gives_five_false_lines() {
    let dir = fresh("empty");
    let lines = run(&dir, NOW, &args(&["help"]));
    assert_eq!(lines.len(), 5);
    for (l, case) in lines.iter().zip(HELP_CASES) {
        assert!(
            l.contains(&format!("\"case\":\"{case}\",\"ok\":false")),
            "{l}"
        );
    }
}

#[test]
fn help_with_only_a_self_line_gives_every_case_false() {
    let dir = fresh("self");
    fs::write(
        dir.join("engine.log"),
        "{\"at\":\"2026-12-24T11:30:00.000Z\",\"self\":{\"rssMb\":40}}\n",
    )
    .unwrap();
    for r in compare_help(&dir, NOW, "1w").unwrap() {
        assert!(!r.ok, "{}", r.case);
        assert_eq!(r.panel, None, "{}", r.case);
    }
}

#[test]
fn help_bad_lines_and_an_unknown_window_write_nothing_wrong() {
    let dir = fresh("bad");
    fs::write(dir.join("engine.log"), "not json\nnull\n[1]\n{\"at\":3}\n").unwrap();
    fs::write(dir.join("results.jsonl"), "{broken\n").unwrap();
    assert!(run(&dir, NOW, &args(&["help", "--window", "2h"])).is_empty());
    assert!(run(&dir, NOW, &args(&["nothing"])).is_empty());
    let lines = run(&dir, NOW, &args(&["help"]));
    assert_eq!(lines.len(), 5);
    assert!(lines.iter().all(|l| l.contains("\"ok\":false")));
}

#[test]
fn help_a_process_ended_twice_under_new_pids_counts_once() {
    let dir = fresh("twice");
    let end = |h: i64, pid: u32, target: &str, mb: u32| {
        format!(
            "{{\"at\":\"{}\",\"act\":{{\"act\":\"end\",\"subject\":\"process\",\"rule\":\"idle-tool-servers\",\"target\":\"{pid} ({target})\",\"done\":true,\"freedMb\":{mb}}}}}",
            swarmjanitor::log::iso(NOW - h * HOUR)
        )
    };
    let text = [
        end(5, 301, "node land.mjs", 15),
        end(4, 302, "node land.mjs", 15),
        end(2, 900, "node other.mjs", 7),
    ]
    .join("\n");
    fs::write(dir.join("engine.log"), text + "\n").unwrap();
    let r = compare_help(&dir, NOW, "6h").unwrap();
    assert_eq!(r[2].plain, Some(Val::Num(22.0)));
    assert_eq!(r[2].panel, Some(Val::Num(22.0)));
    assert!(r[2].ok);
}

#[test]
fn help_the_disk_date_is_reached_projected_or_empty() {
    let t = |h: i64| (1_798_070_400_000 + h * HOUR) as f64;
    let reached = disk_full_at(&[
        (t(0), 10.0 * GB),
        (t(1), 7.0 * GB),
        (t(2), 14.0 * GB - 15.0 * GB),
    ]);
    assert_eq!(
        reached,
        (Some("2026-12-24T02:00:00.000Z".into()), Some("reached"))
    );
    let projected = disk_full_at(&[(t(0), 10.0 * GB), (t(1), 8.0 * GB)]);
    assert_eq!(
        projected,
        (Some("2026-12-24T05:00:00.000Z".into()), Some("projected"))
    );
    assert_eq!(
        disk_full_at(&[(t(0), 10.0 * GB), (t(1), 12.0 * GB)]),
        (None, None)
    );
    assert_eq!(disk_full_at(&[(t(0), 10.0 * GB)]), (None, None));
}

fn ok_check(_: &str) -> Result<Outcome, String> {
    Ok(Outcome {
        finished_acted: true,
        keep_stays: true,
    })
}

#[test]
fn finds_finished_full_writes_one_line_with_no_miss_and_no_fault() {
    let dir = fresh("full");
    let f = finds_finished(
        &dir,
        "node",
        &rules(&["a", "b", "c", "d"]),
        100,
        &mut ok_check,
        &mut || NOW,
        None,
    )
    .unwrap();
    assert!(f.ok);
    assert_eq!(
        results(&dir),
        ["{\"at\":\"2026-12-24T12:30:00.000Z\",\"check\":\"finds-finished\",\"engine\":\"node\",\"cleared\":100,\"missed\":0}"]
    );
}

#[test]
fn finds_finished_misses_above_five_percent_fail_and_five_stay_within() {
    let dir = fresh("miss");
    let f = finds_finished(
        &dir,
        "node",
        &rules(&["a", "b", "c", "d"]),
        100,
        &mut |r: &str| {
            Ok(Outcome {
                finished_acted: r != "c",
                keep_stays: true,
            })
        },
        &mut || NOW,
        None,
    )
    .unwrap();
    assert_eq!((f.cleared, f.missed, f.ok), (75, 25, false));
    assert_eq!(f.by_kind, vec![("c".to_string(), 25)]);
    assert!(!results(&dir)[0].contains("fault"));
    let mut n = 0;
    let small = finds_finished(
        &dir,
        "node",
        &rules(&["a", "b", "c", "d"]),
        100,
        &mut |_: &str| {
            n += 1;
            Ok(Outcome {
                finished_acted: n > 5,
                keep_stays: true,
            })
        },
        &mut || NOW,
        None,
    )
    .unwrap();
    assert_eq!((small.missed, small.ok), (5, true));
}

#[test]
fn finds_finished_a_lost_kept_item_writes_fault_and_fails() {
    let dir = fresh("lost");
    let f = finds_finished(
        &dir,
        "node",
        &rules(&["a", "b", "c", "d"]),
        100,
        &mut |r: &str| {
            Ok(Outcome {
                finished_acted: true,
                keep_stays: r != "b",
            })
        },
        &mut || NOW,
        None,
    )
    .unwrap();
    assert!(!f.ok);
    assert!(results(&dir)[0].ends_with(",\"cleared\":100,\"missed\":0,\"fault\":true}"));
}

fn lock_free(dir: &Path) -> bool {
    fs::read_to_string(dir.join(LOCK)).map_or(true, |t| t.trim().is_empty())
}

#[test]
fn finds_finished_scheduled_runs_skip_a_fresh_lock_and_take_a_stale_one() {
    let dir = fresh("sched");
    let mut load = || Ok(rules(&["a", "b"]));
    let done = scheduled(
        &dir,
        "node",
        100,
        &mut load,
        &mut ok_check,
        &mut || NOW,
        MAX_RUN_MS,
    );
    assert!(matches!(done, Status::Done(_)));
    assert_eq!(results(&dir).len(), 1);
    assert!(lock_free(&dir), "the lock is freed");

    let skip = fresh("skip");
    let t = 1_000_000;
    fs::write(skip.join(LOCK), t.to_string()).unwrap();
    let r = scheduled(
        &skip,
        "node",
        100,
        &mut load,
        &mut ok_check,
        &mut || t + 60_000,
        MAX_RUN_MS,
    );
    assert_eq!(r, Status::Skipped);
    assert!(results(&skip).is_empty());
    let stale = scheduled(
        &skip,
        "node",
        100,
        &mut load,
        &mut ok_check,
        &mut || t + 3 * HOUR,
        MAX_RUN_MS,
    );
    assert!(
        matches!(stale, Status::Done(_)),
        "a lock older than the cap is a dead run's"
    );
}

#[test]
fn finds_finished_a_run_cut_short_or_unable_to_load_writes_no_line_and_frees_the_lock() {
    let dir = fresh("fail");
    let t = std::cell::Cell::new(0i64);
    let mut slow = |_: &str| {
        t.set(t.get() + 10 * 60_000);
        ok_check("")
    };
    let cut = scheduled(
        &dir,
        "node",
        100,
        &mut || Ok(rules(&["a", "b"])),
        &mut slow,
        &mut || t.get(),
        30 * 60_000,
    );
    assert!(matches!(cut, Status::Failed(_)));
    assert!(results(&dir).is_empty());
    assert!(lock_free(&dir));
    let broken = scheduled(
        &dir,
        "node",
        100,
        &mut || Err("rules unreadable".to_string()),
        &mut ok_check,
        &mut || NOW,
        MAX_RUN_MS,
    );
    assert!(matches!(broken, Status::Failed(_)));
    assert!(results(&dir).is_empty());
    assert!(lock_free(&dir));
    // The entry point has no planted pairs yet: it writes no line, scheduled or not.
    assert!(run(&dir, NOW, &args(&["finds-finished", "--scheduled"])).is_empty());
    assert!(run(&dir, NOW, &args(&["finds-finished", "--count", "200"])).is_empty());
    assert!(results(&dir).is_empty());
    assert!(lock_free(&dir));
}

#[test]
fn finds_finished_choice_follows_the_setting_and_the_checkout() {
    let checkout = fresh("checkout");
    fs::create_dir_all(checkout.join("ops")).unwrap();
    fs::create_dir_all(checkout.join(".git")).unwrap();
    fs::write(checkout.join("ops/finds-finished.mjs"), "").unwrap();
    let copy = fresh("copy");
    fs::create_dir_all(copy.join("ops")).unwrap();
    fs::write(copy.join("ops/finds-finished.mjs"), "").unwrap();
    assert!(is_checkout(&checkout));
    assert!(!is_checkout(&copy));
    let settings = |name: &str, text: Option<&str>| {
        let d = fresh(name);
        if let Some(t) = text {
            fs::write(d.join("settings.json"), t).unwrap();
        }
        d
    };
    let none = settings("none", None);
    assert_eq!(finds_finished_config(&none, Some(&checkout)), Config::On);
    assert_eq!(finds_finished_config(&none, Some(&copy)), Config::Off);
    assert_eq!(finds_finished_config(&none, None), Config::Off);
    let off = settings("off", Some("{\"findsFinished\":false}"));
    assert_eq!(finds_finished_config(&off, Some(&checkout)), Config::Off);
    let on = settings("on", Some("{\"findsFinished\":true}"));
    assert_eq!(finds_finished_config(&on, Some(&copy)), Config::On);
    let bad = settings("bad", Some("{\"findsFinished\":\"yes\"}"));
    assert!(matches!(
        finds_finished_config(&bad, Some(&checkout)),
        Config::Error(_)
    ));
    let text = finds_finished_plist(&checkout, "/opt/made-up/bin/node", "/x/log");
    assert!(text.contains("<key>StartInterval</key><integer>3600</integer>"));
    assert!(text.contains("<key>Nice</key><integer>15</integer>"));
    assert!(text.contains("<key>ProcessType</key><string>Background</string>"));
    assert!(text.contains("RunAtLoad") && text.contains("--scheduled"));
}

fn both_input(name: &str) -> PathBuf {
    let d = fresh(name);
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/chk_both/input");
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        fs::copy(e.path(), d.join(e.file_name())).unwrap();
    }
    d
}

/// 2026-12-20T13:30:00.000Z, the `now` of the Node run on the two-log fixture.
const BOTH_NOW: i64 = 1_797_773_400_000;

#[test]
fn help_with_acts_only_in_the_light_log_is_five_ok_lines() {
    let dir = both_input("light-only");
    let mut acts: Vec<String> = Vec::new();
    let mut keep: Vec<String> = Vec::new();
    for l in fs::read_to_string(dir.join("engine.log")).unwrap().lines() {
        if l.contains("\"act\":{") {
            acts.push(l.to_string());
        } else {
            keep.push(l.to_string());
        }
    }
    for l in fs::read_to_string(dir.join("rust.log")).unwrap().lines() {
        if !acts.iter().any(|a| a == l) {
            acts.push(l.to_string());
        }
    }
    fs::write(dir.join("engine.log"), keep.join("\n") + "\n").unwrap();
    fs::write(dir.join("rust.log"), acts.join("\n") + "\n").unwrap();
    let lines = run(&dir, BOTH_NOW, &args(&["help", "--window", "1d"]));
    assert_eq!(lines.len(), 5);
    assert!(lines.iter().all(|l| l.contains("\"ok\":true")), "{lines:?}");
}

#[test]
fn both_logs_parity_help_lines_equal_the_node_lines() {
    let dir = both_input("both");
    let got: Vec<String> = run(&dir, BOTH_NOW, &args(&["help", "--window", "1d"]))
        .iter()
        .map(|l| l.trim_end().to_string())
        .collect();
    let want: Vec<String> = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/chk_both/expected.jsonl"),
    )
    .unwrap()
    .lines()
    .skip(7)
    .map(str::to_string)
    .collect();
    assert_eq!(got, want);
}
