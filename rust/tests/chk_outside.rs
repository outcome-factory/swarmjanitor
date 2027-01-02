//! The check "outside" in Rust gives the lines the Node check (`src/outside-check.mjs`) wrote on the same saved data:
//! `tests/fixtures/chk_outside/hour` is one hour of made-up logs and a walk, and `expected.jsonl` is what the Node check
//! wrote over it with the same `now`. The machine is the real one: every target and listed folder is a made-up path
//! that does not exist, or `/` and `/tmp`, which exist on every test machine, and no program holds the fixture's lock.

use std::fs;
use std::path::{Path, PathBuf};
use swarmjanitor::chk_outside::{run, LOCK_FILE};

/// 2026-12-24T12:00:30Z: the window ends at 12:00.
const NOW: i64 = 1_798_113_630_000;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/chk_outside")
        .join(name)
}

/// A fresh copy of a fixture folder in the temp folder.
fn copy_of(name: &str, tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("chk-outside-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for e in fs::read_dir(fixture(name)).unwrap() {
        let e = e.unwrap();
        fs::copy(e.path(), dir.join(e.file_name())).unwrap();
    }
    dir
}

fn expected(name: &str) -> Vec<String> {
    fs::read_to_string(fixture(name))
        .unwrap()
        .split_inclusive('\n')
        .map(str::to_string)
        .collect()
}

fn results(dir: &Path) -> String {
    fs::read_to_string(dir.join("results.jsonl")).unwrap_or_default()
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

#[test]
fn an_hour_of_saved_data_gives_the_lines_the_node_check_wrote() {
    let dir = copy_of("hour", "hour");
    let want = expected("expected.jsonl");
    let got = run(&dir, NOW, &[]);
    assert_eq!(got.len(), 11);
    for (g, w) in got.iter().zip(&want) {
        assert_eq!(g, w);
    }
    assert_eq!(results(&dir), want.concat());
    // The sizes of the folders the walk left alone are kept as the Node check keeps them; the nested one is left out.
    assert_eq!(
        fs::read_to_string(dir.join("outside-du.json")).unwrap(),
        "{\"/swarmjanitor-fixture/b1\":0,\"/swarmjanitor-fixture/k1\":0,\"/swarmjanitor-fixture/k2\":0}\n"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_empty_settings_folder_gives_the_lines_the_node_check_wrote() {
    let dir = copy_of("empty", "empty");
    let want = expected("expected-empty.jsonl");
    assert_eq!(run(&dir, NOW, &[]), want);
    assert_eq!(results(&dir), want.concat());
    assert!(!dir.join("outside-du.json").exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn no_write_measures_and_adds_no_line() {
    let dir = copy_of("hour", "nowrite");
    let got = run(&dir, NOW, &args(&["--no-write"]));
    assert_eq!(got, expected("expected.jsonl"));
    assert!(!dir.join("results.jsonl").exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hours_accepts_only_the_scorecard_windows() {
    let dir = copy_of("hour", "hours");
    for bad in [
        &["--hours", "5"][..],
        &["--hours"][..],
        &["--hours", "x"][..],
    ] {
        assert!(run(&dir, NOW, &args(bad)).is_empty(), "{bad:?}");
    }
    assert!(!dir.join("results.jsonl").exists());
    // The other windows measure: a week holds the same hour of data.
    assert_eq!(
        run(&dir, NOW, &args(&["--hours", "168", "--no-write"])).len(),
        11
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_fresh_lock_skips_a_run_and_a_run_adds_its_lines_once_and_frees_the_lock() {
    let dir = copy_of("hour", "sched");
    let at = "2026-12-24T12:00:30.000Z";
    fs::write(dir.join(LOCK_FILE), (NOW - 60_000).to_string()).unwrap();
    assert_eq!(
        run(&dir, NOW, &args(&["--scheduled"])),
        [format!("{{\"at\":\"{at}\",\"status\":\"skipped\"}}\n")]
    );
    assert!(dir.join(LOCK_FILE).exists());
    assert_eq!(results(&dir), "");
    // A lock of a dead run (older than 45 minutes) is taken over.
    fs::write(dir.join(LOCK_FILE), (NOW - 60 * 60_000).to_string()).unwrap();
    assert_eq!(
        run(&dir, NOW, &args(&["--scheduled"])),
        [format!(
            "{{\"at\":\"{at}\",\"status\":\"done\",\"lines\":11,\"ok\":10}}\n"
        )]
    );
    assert!(!dir.join(LOCK_FILE).exists());
    assert_eq!(results(&dir), expected("expected.jsonl").concat());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_failed_scheduled_run_writes_no_line_and_frees_the_lock() {
    let dir = copy_of("hour", "failed");
    assert_eq!(
        run(&dir, NOW, &args(&["--scheduled", "--hours", "5"])),
        ["{\"at\":\"2026-12-24T12:00:30.000Z\",\"status\":\"failed\",\"error\":\"--hours is 6, 24, 168 or 720\"}\n"]
    );
    assert!(!dir.join(LOCK_FILE).exists());
    assert_eq!(results(&dir), "");
    fs::remove_dir_all(dir).unwrap();
}

/// A bad-data case: its tag, the files written, and the message Node throws.
type Case = (
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static str,
);

#[test]
fn bad_data_fails_as_the_node_check_fails() {
    // The messages the Node check throws on the same files (run once with node).
    let cases: [Case; 3] = [
        (
            "nullline",
            &[(
                "rust.log",
                "{\"at\":\"2026-12-24T11:00:00.000Z\",\"act\":{\"done\":true,\"act\":\"end\",\"target\":\"1 (a)\"}}\nnull\n",
            )],
            "Cannot read properties of null (reading 'act')",
        ),
        (
            "rowsobject",
            &[
                ("rust.log", "{\"at\":\"2026-12-24T11:00:00.000Z\",\"self\":{\"rssMb\":1}}\n"),
                ("status.json", "{\"at\":\"2026-12-24T11:50:00.000Z\",\"rows\":{\"a\":1}}"),
            ],
            "rows is not iterable",
        ),
        (
            "nullrow",
            &[
                ("rust.log", "{\"at\":\"2026-12-24T11:00:00.000Z\",\"self\":{\"rssMb\":1}}\n"),
                ("status.json", "{\"at\":\"2026-12-24T11:50:00.000Z\",\"rows\":[null]}"),
            ],
            "Cannot read properties of null (reading 'counts')",
        ),
    ];
    for (tag, files, error) in cases {
        let dir = copy_of("empty", tag);
        for (f, t) in files {
            fs::write(dir.join(f), t).unwrap();
        }
        let got = run(&dir, NOW, &args(&["--scheduled"]));
        assert_eq!(
            got,
            [format!(
                "{{\"at\":\"2026-12-24T12:00:30.000Z\",\"status\":\"failed\",\"error\":\"{error}\"}}\n"
            )],
            "{tag}"
        );
        assert!(run(&dir, NOW, &[]).is_empty());
        assert_eq!(results(&dir), "");
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn a_status_file_that_is_not_json_gives_no_walk_numbers() {
    let dir = copy_of("hour", "garbage");
    fs::write(dir.join("status.json"), "garbage").unwrap();
    let got = run(&dir, NOW, &args(&["--no-write"]));
    for l in &got[2..4] {
        assert!(
            l.contains("\"reason\":\"both empty\",\"node\":null,\"rust\":null,\"outside\":null"),
            "{l}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

/// The outside check shares no code with the cleaning: it names no module of the crate but the JSON reader and the
/// one writer of results.jsonl (the rule of `src/outside-check.mjs` and `src/score-check.mjs`).
#[test]
fn the_outside_check_names_no_module_of_the_crate_but_json_and_fullpass() {
    let text = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/chk_outside.rs"))
        .unwrap();
    let named: Vec<&str> = text
        .match_indices("crate::")
        .map(|(i, _)| {
            let rest = &text[i + "crate::".len()..];
            let end = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            &rest[..end]
        })
        .collect();
    assert!(!named.is_empty());
    for m in &named {
        assert!(
            *m == "json" || *m == "fullpass",
            "chk_outside.rs names crate::{m}"
        );
    }
    for w in ["super::super", "swarmjanitor::", "use super::*;\nuse crate"] {
        assert!(!text.contains(w), "chk_outside.rs names {w}");
    }
}
