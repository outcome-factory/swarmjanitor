//! The `history-hour` and `split` checks of `src/totals.mjs`, ported to `chk_totals.rs`. The parity test runs the port
//! on a saved settings folder and compares each line with the lines the Node code wrote on the same folder at the
//! same time (`fixtures/chk_totals/expected.jsonl`, made once by running `checkHours` then `checkSplits`). The other
//! tests mirror `test/totals.test.mjs`, with made-up data only.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use swarmjanitor::chk_totals::{fold_acts, hour_of, read_total, run, store_hours};
use swarmjanitor::json::{parse, Json};
use swarmjanitor::log::iso;

const T0: i64 = 1_797_724_800_000; // 2026-12-20T00:00:00Z
const HOUR: i64 = 3_600_000;

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tmp() -> Tmp {
    let p = std::env::temp_dir().join(format!(
        "sj-chk-totals-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    Tmp(p)
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let p = e.path();
        if p.is_dir() {
            copy_dir(&p, &to.join(e.file_name()));
        } else {
            fs::copy(&p, to.join(e.file_name())).unwrap();
        }
    }
}

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/chk_totals")
}

fn args(a: &str) -> Vec<String> {
    vec![a.to_string()]
}

fn hours(dir: &Path, now: i64) -> Vec<(String, bool)> {
    run(dir, now, &args("history-hours"))
        .iter()
        .map(|l| {
            let j = parse(l.trim_end()).unwrap();
            (
                j.get("case").and_then(Json::as_str).unwrap().to_string(),
                j.get("ok").and_then(Json::as_bool).unwrap(),
            )
        })
        .collect()
}

fn case(h: i64, ok: bool) -> (String, bool) {
    (format!("2026-12-20T{h:02}"), ok)
}

/// A small made-up random source, so each run holds the same data (the one of the Node test).
struct Rng(u32);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from(self.0) / 4_294_967_296.0
    }
}

const APPS: [&str; 4] = ["Alpha", "Beta", "Gamma", "Delta"];
const RULES: [&str; 3] = ["test-folders", "idle-server", "dead-run"];

/// One made-up act line of the hour `h`.
fn line(r: &mut Rng, at: i64, h: i64) -> Json {
    let done = r.next() > 0.1;
    let a = (r.next() * APPS.len() as f64) as usize;
    let folder = r.next() > 0.3;
    let size = (r.next() * 1e6).floor();
    let freed = if !done {
        String::new()
    } else if folder {
        format!(",\"freedBytes\":{}", size as i64 * 300)
    } else {
        // Whole numbers, as in the Node test, so a plain sum in another order gives the same total.
        format!(",\"freedMb\":{}", (size / 1000.0).floor())
    };
    let text = format!(
        r#"{{"at":"{}","act":{{"act":"{}","target":"/work/{}/run","rule":"{}","maker":{{"app":"{}","company":"{} Co","type":"t","source":"host/repo-{a}","agent":"agent-one","session":"session-{h}"}},"done":{done}{freed}}}}}"#,
        iso(at),
        if folder { "remove" } else { "end" },
        APPS[a],
        RULES[a % RULES.len()],
        APPS[a],
        APPS[a]
    );
    parse(&text).unwrap()
}

fn plain_sum(lines: &[Json]) -> [f64; 4] {
    let mut s = [0.0; 4];
    for l in lines {
        let a = l.get("act").unwrap();
        if a.get("done").is_some_and(Json::is_true) {
            s[0] += 1.0;
            s[1] += a.get("freedBytes").and_then(Json::as_f64).unwrap_or(0.0);
            s[2] += a.get("freedMb").and_then(Json::as_f64).unwrap_or(0.0);
        } else {
            s[3] += 1.0;
        }
    }
    s
}

fn write_lines(file: &Path, head: Option<i64>, lines: &[Json]) {
    let mut text = String::new();
    if let Some(at) = head {
        text.push_str(&format!("{{\"at\":\"{}\",\"start\":1}}\n", iso(at)));
    }
    for l in lines {
        text.push_str(&l.render());
        text.push('\n');
    }
    fs::write(file, text).unwrap();
}

fn of_hour(lines: &[Json], h: i64) -> Vec<Json> {
    let hour = hour_of((T0 + h * HOUR) as f64);
    lines
        .iter()
        .filter(|l| {
            l.get("at")
                .and_then(Json::as_str)
                .unwrap()
                .starts_with(&hour)
        })
        .cloned()
        .collect()
}

#[test]
fn the_port_writes_the_lines_node_wrote_on_the_same_folder() {
    let t = tmp();
    copy_dir(&fixture().join("input"), &t.0);
    let now = T0 + 5 * HOUR + 10 * 60_000;
    let mut got = run(&t.0, now, &args("history-hours"));
    got.extend(run(&t.0, now, &args("splits")));
    let want = fs::read_to_string(fixture().join("expected.jsonl")).unwrap();
    let want: Vec<String> = want.lines().map(|l| format!("{l}\n")).collect();
    assert_eq!(got.len(), want.len());
    for (g, w) in got.iter().zip(&want) {
        assert_eq!(g, w);
    }
    // The lines returned are the lines appended.
    let results = fs::read_to_string(t.0.join("results.jsonl")).unwrap();
    assert!(results.ends_with(&want.concat()));
    // The seeded act file, its start and the kept totals are the ones Node left.
    assert_eq!(
        fs::read_to_string(t.0.join("acts.jsonl")).unwrap(),
        fs::read_to_string(fixture().join("expected-acts.jsonl")).unwrap()
    );
    assert_eq!(
        fs::read_to_string(t.0.join("acts-start.json")).unwrap(),
        fs::read_to_string(fixture().join("expected-acts-start.json")).unwrap()
    );
    let total = read_total(&t.0, 3.0, now as f64);
    let want_total = parse(&fs::read_to_string(fixture().join("expected-total.json")).unwrap())
        .unwrap()
        .arr()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(total.to_vec(), want_total);
    // A second run writes no hour again.
    assert!(run(&t.0, now, &args("history-hours")).is_empty());
}

#[test]
fn a_log_filled_once_gives_the_same_totals_as_the_log_and_each_full_hour_a_line() {
    let t = tmp();
    let mut r = Rng(7);
    let mut lines = Vec::new();
    // Hours 5 to 12; the log starts in the middle of hour 5, and hour 9 holds no act at all.
    for h in 5..=12 {
        if h == 9 {
            continue;
        }
        for i in 0..40 {
            let at = T0 + h * HOUR + if h == 5 { 1_800_000 } else { 0 } + i * 60_000;
            lines.push(line(&mut r, at, h));
        }
    }
    write_lines(
        &t.0.join("engine.log"),
        Some(T0 + 5 * HOUR + 1_800_000),
        &lines,
    );
    let now = T0 + 12 * HOUR + 30 * 60_000;
    // Hour 5 is partial (not checked), hours 6 to 11 are full; hour 12 is still running.
    assert_eq!(
        hours(&t.0, now),
        (6..=11).map(|h| case(h, true)).collect::<Vec<_>>()
    );
    let results = fs::read_to_string(t.0.join("results.jsonl")).unwrap();
    assert_eq!(results.lines().count(), 6);
    let first = results.lines().next().unwrap();
    assert!(first.starts_with(&format!(
        "{{\"at\":\"{}\",\"check\":\"history-hour\",\"case\":",
        iso(now)
    )));
    assert_eq!(read_total(&t.0, 3.0, now as f64), plain_sum(&lines));
    for h in 5..=12 {
        let hour = T0 + h * HOUR;
        let one = read_total(&t.0, 0.0, hour as f64);
        assert_eq!(one, plain_sum(&of_hour(&lines, h)), "hour {h}");
    }
    assert!(hours(&t.0, now).is_empty());
    assert_eq!(hours(&t.0, now + HOUR), vec![case(12, true)]);
}

#[test]
fn a_stored_hour_that_was_checked_and_is_wrong_is_rewritten_and_then_reads_ok() {
    let t = tmp();
    let mut r = Rng(5);
    let mut lines = Vec::new();
    for h in 1..=3 {
        for i in 0..12 {
            lines.push(line(&mut r, T0 + h * HOUR + i * 60_000, h));
        }
    }
    write_lines(&t.0.join("engine.log"), Some(T0), &lines);
    let now = T0 + 4 * HOUR;
    assert!(hours(&t.0, now).iter().all(|(_, ok)| *ok));
    // Hour 2 is later stored wrong (an act lost at a restart).
    let h2 = of_hour(&lines, 2);
    store_hours(&t.0, &fold_acts(&h2[..11]));
    assert_ne!(read_total(&t.0, 2.0, now as f64), plain_sum(&lines));
    assert_eq!(hours(&t.0, now), vec![case(2, true)]);
    assert_eq!(read_total(&t.0, 2.0, now as f64), plain_sum(&lines));
    assert!(hours(&t.0, now).is_empty());
}

/// What the live part leaves: each act in the kept act file and in its day file.
fn live(dir: &Path, r: &mut Rng, from: i64, to: i64, each: i64) -> Vec<Json> {
    let mut lines = Vec::new();
    for h in from..=to {
        for i in 0..each {
            lines.push(line(r, T0 + h * HOUR + 60_000 + i * 60_000, h));
        }
    }
    let mut text = fs::read_to_string(dir.join("acts.jsonl")).unwrap_or_default();
    for l in &lines {
        text.push_str(&l.render());
        text.push('\n');
    }
    fs::write(dir.join("acts.jsonl"), text).unwrap();
    store_hours(dir, &fold_acts(&lines));
    lines
}

#[test]
fn three_hours_in_a_row_give_three_ok_lines_one_for_each_hour() {
    let t = tmp();
    let mut r = Rng(42);
    assert!(hours(&t.0, T0 + 15 * HOUR + 5000).is_empty());
    live(&t.0, &mut r, 15, 18, 6);
    let mut got = Vec::new();
    for h in [16, 17, 18, 19] {
        got.extend(hours(&t.0, T0 + h * HOUR + 12_000));
    }
    // Hour 15 began before the file did: it is the one partial hour, never checked.
    assert_eq!(got, [16, 17, 18].map(|h| case(h, true)).to_vec(), "{got:?}");
    assert!(hours(&t.0, T0 + 19 * HOUR + 12_000).is_empty());
}

#[test]
fn a_wrong_kept_hour_is_written_false_once_repaired_then_ok() {
    let t = tmp();
    let mut r = Rng(43);
    let clock = T0 + 15 * HOUR + 5000;
    hours(&t.0, clock);
    let lines = live(&t.0, &mut r, 16, 17, 6);
    let clock = T0 + 17 * HOUR + 12_000;
    // The kept hour 16 lost an act.
    store_hours(&t.0, &fold_acts(&of_hour(&lines, 16)[1..]));
    assert_eq!(hours(&t.0, clock), vec![case(16, false), case(16, true)]);
    assert_eq!(read_total(&t.0, 2.0, clock as f64), plain_sum(&lines));
    assert!(hours(&t.0, clock).is_empty());
}

#[test]
fn the_act_file_is_pruned_at_sixty_days() {
    let t = tmp();
    let mut r = Rng(44);
    live(&t.0, &mut r, 1, 1, 6);
    hours(&t.0, T0 + 61 * 24 * HOUR);
    assert_eq!(fs::read_to_string(t.0.join("acts.jsonl")).unwrap(), "");
}

#[test]
fn an_empty_folder_writes_nothing_and_seeds_the_start() {
    let t = tmp();
    let now = T0 + 3 * HOUR + 1;
    assert!(run(&t.0, now, &args("history-hours")).is_empty());
    assert!(run(&t.0, now, &args("splits")).is_empty());
    assert!(run(&t.0, now, &args("nothing")).is_empty());
    assert!(run(&t.0, now, &[]).is_empty());
    assert!(!t.0.join("results.jsonl").exists());
    assert_eq!(
        fs::read_to_string(t.0.join("acts-start.json")).unwrap(),
        format!("{{\"at\":{now}}}\n")
    );
}

#[test]
fn splits_wait_for_a_full_hour_of_the_log() {
    let t = tmp();
    let mut r = Rng(3);
    let lines: Vec<Json> = (0..5)
        .map(|i| line(&mut r, T0 + HOUR + i * 1000, 1))
        .collect();
    write_lines(&t.0.join("engine.log"), Some(T0 + HOUR), &lines);
    // The log starts in hour 1: hour 2 is its first full hour, and it has not ended.
    assert!(run(&t.0, T0 + 2 * HOUR + 30 * 60_000, &args("splits")).is_empty());
    let got = run(&t.0, T0 + 3 * HOUR + 1, &args("splits"));
    assert_eq!(got.len(), 7);
    // Nothing was cleared in hour 2 and the log holds no act of it: both sides are 0, so true.
    assert!(got.iter().all(|l| l.ends_with("\"ok\":true}\n")));
}

#[test]
fn bad_lines_and_a_broken_day_file_count_as_nothing() {
    let t = tmp();
    let mut r = Rng(11);
    let lines: Vec<Json> = (0..10)
        .map(|i| line(&mut r, T0 + 2 * HOUR + i * 60_000, 2))
        .collect();
    let mut text = format!("{{\"at\":\"{}\",\"start\":1}}\n", iso(T0 + HOUR));
    text.push_str("not json\nnull\n[1,2]\n{\"at\":\"later\",\"act\":{\"done\":true}}\n");
    for l in &lines {
        text.push_str(&l.render());
        text.push('\n');
    }
    fs::write(t.0.join("engine.log"), text).unwrap();
    fs::write(
        t.0.join("results.jsonl"),
        "garbage\n{\"check\":\"history-hour\"}\n",
    )
    .unwrap();
    fs::create_dir_all(t.0.join("totals")).unwrap();
    fs::write(t.0.join("totals/2026-12-20.json.gz"), b"not gzip").unwrap();
    let now = T0 + 3 * HOUR + 1;
    assert_eq!(hours(&t.0, now), vec![case(2, true)]);
    assert_eq!(read_total(&t.0, 1.0, now as f64), plain_sum(&lines));
    // The log's first act is in hour 2: the window starts at hour 3.
    let splits = run(&t.0, now + HOUR, &args("splits"));
    assert_eq!(splits.len(), 7);
    assert!(splits.iter().all(|l| l.ends_with("\"ok\":true}\n")));
}

fn both() -> PathBuf {
    fixture().parent().unwrap().join("chk_both")
}

/// Every line of `file` of the saved folder, as text.
fn text_lines(file: &Path) -> Vec<String> {
    fs::read_to_string(file)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn splits_with_acts_only_in_the_light_log_are_seven_ok_lines() {
    let t = tmp();
    copy_dir(&both().join("input"), &t.0);
    // Every act moves to rust.log (once); engine.log keeps its other lines.
    let mut acts: Vec<String> = Vec::new();
    let mut keep: Vec<String> = Vec::new();
    for l in text_lines(&t.0.join("engine.log")) {
        if l.contains("\"act\":{") {
            acts.push(l);
        } else {
            keep.push(l);
        }
    }
    for l in text_lines(&t.0.join("rust.log")) {
        if !acts.contains(&l) {
            acts.push(l);
        }
    }
    fs::write(t.0.join("engine.log"), keep.join("\n") + "\n").unwrap();
    fs::write(t.0.join("rust.log"), acts.join("\n") + "\n").unwrap();
    let now = T0 + 12 * HOUR + 30 * 60_000;
    hours(&t.0, now);
    let lines = run(&t.0, now, &args("splits"));
    assert_eq!(lines.len(), 7);
    assert!(lines.iter().all(|l| l.contains("\"ok\":true")), "{lines:?}");
}

#[test]
fn a_window_of_only_stopped_programs_is_seven_ok_lines_and_a_folder_of_unknown_source_is_not() {
    let act = |at: i64, maker: &str, rest: &str| {
        format!(
            "{{\"at\":\"{}\",\"act\":{{{rest},\"rule\":\"r1\",\"maker\":{maker},\"done\":true}}}}",
            iso(at)
        )
    };
    let now = T0 + 12 * HOUR + 30 * 60_000;
    let mut oks = Vec::new();
    for (maker, rest) in [
        (
            r#"{"type":"process","app":"Browser","company":"Acme"}"#,
            r#""act":"end","freedMb":5"#,
        ),
        (
            r#"{"type":"build-cache","app":"Editor","company":"Acme"}"#,
            r#""act":"remove","freedBytes":5"#,
        ),
    ] {
        let t = tmp();
        let lines: Vec<String> = [T0 + 60_000, T0 + HOUR + 60_000, T0 + 2 * HOUR + 60_000]
            .iter()
            .map(|&a| act(a, maker, rest))
            .collect();
        fs::write(t.0.join("engine.log"), lines.join("\n") + "\n").unwrap();
        hours(&t.0, now);
        let got = run(&t.0, now, &args("splits"));
        assert_eq!(got.len(), 7);
        oks.push(
            got.iter()
                .map(|l| l.contains("\"ok\":true"))
                .collect::<Vec<_>>(),
        );
    }
    assert!(oks[0].iter().all(|&b| b), "{oks:?}");
    // The source of a folder stays unknown: that split is still false (source is the third split).
    assert!(!oks[1][2], "{oks:?}");
}

#[test]
fn splits_with_nothing_cleared_are_seven_ok_lines() {
    let t = tmp();
    fs::write(
        t.0.join("engine.log"),
        "{\"at\":\"2026-12-20T05:01:00.000Z\",\"start\":1}\n",
    )
    .unwrap();
    let now = T0 + 12 * HOUR + 30 * 60_000;
    hours(&t.0, now);
    let lines = run(&t.0, now, &args("splits"));
    assert_eq!(lines.len(), 7);
    assert!(lines.iter().all(|l| l.contains("\"ok\":true")), "{lines:?}");
}

#[test]
fn both_logs_parity_split_lines_equal_the_node_lines() {
    let t = tmp();
    copy_dir(&both().join("input"), &t.0);
    let now = T0 + 12 * HOUR + 30 * 60_000;
    hours(&t.0, now);
    let got: Vec<String> = run(&t.0, now, &args("splits"))
        .iter()
        .map(|l| l.trim_end().to_string())
        .collect();
    let want = text_lines(&both().join("expected.jsonl"));
    assert_eq!(got, want[..7]);
}

/// One made-up act line at `at` with `freed` bytes.
fn act_at(at: i64, rule: &str, freed: i64) -> Json {
    parse(&format!(
        r#"{{"at":"{}","act":{{"act":"remove","target":"/tmp/{rule}","rule":"{rule}","maker":{{"app":"Editor","company":"Acme","type":"build-cache","source":"tmp","agent":"desktop","session":"s1"}},"done":true,"freedBytes":{freed}}}}}"#,
        iso(at)
    ))
    .unwrap()
}

fn split_lines(dir: &Path, now: i64) -> Vec<Json> {
    run(dir, now, &args("splits"))
        .iter()
        .map(|l| parse(l.trim_end()).unwrap())
        .collect()
}

#[test]
fn an_older_log_that_starts_days_before_its_first_act_does_not_stretch_the_window() {
    let t = tmp();
    let now = T0 + 2 * 24 * HOUR + 12 * HOUR + 30 * 60_000; // the 22nd, 12:30
    let day21 = T0 + 24 * HOUR;
    let day22 = T0 + 2 * 24 * HOUR;
    let node = vec![
        act_at(day21 + 8 * HOUR + 600_000, "r0", 5),
        act_at(day21 + 10 * HOUR + 600_000, "r0", 7),
        act_at(day22 + 7 * HOUR + 600_000, "r1", 9),
    ];
    let light = vec![
        act_at(day22 + 7 * HOUR + 1_200_000, "r2", 11),
        act_at(day22 + 9 * HOUR + 1_200_000, "r2", 13),
    ];
    write_lines(&t.0.join("engine.log"), None, &node);
    // The light log starts on the 20th and holds no act before the 22nd.
    write_lines(&t.0.join("rust.log"), Some(T0), &light);
    let mut kept: Vec<Json> = node.iter().chain(light.iter()).cloned().collect();
    // Kept hours before any act of either log: no log can match them.
    kept.push(act_at(T0 + 10 * HOUR, "r9", 3));
    store_hours(&t.0, &fold_acts(kept.iter()));
    let got = split_lines(&t.0, now);
    assert_eq!(got.len(), 7);
    assert!(got.iter().all(|l| l.get("ok").is_some_and(Json::is_true)));
}

#[test]
fn a_failing_split_line_names_the_sum_of_its_parts_and_the_log_total() {
    let t = tmp();
    let now = T0 + 12 * HOUR + 30 * 60_000;
    write_lines(
        &t.0.join("engine.log"),
        None,
        &[
            act_at(T0 + HOUR + 600_000, "r0", 5),
            act_at(T0 + 3 * HOUR + 600_000, "r0", 7),
        ],
    );
    let kept = [act_at(T0 + 3 * HOUR + 600_000, "r0", 8)];
    store_hours(&t.0, &fold_acts(kept.iter()));
    let got = split_lines(&t.0, now);
    let rule = got
        .iter()
        .find(|l| l.get("case").and_then(Json::as_str) == Some("rule"))
        .unwrap();
    assert!(rule.get("ok").is_some_and(|v| !v.is_true()));
    assert_eq!(rule.get("sum").unwrap().render(), "[1,8,0]");
    assert_eq!(rule.get("log").unwrap().render(), "[1,7,0]");
}

#[test]
fn an_act_in_the_kept_file_and_in_a_log_a_few_ms_apart_counts_once() {
    let t = tmp();
    let now = T0 + 12 * HOUR + 30 * 60_000;
    let a = act_at(T0 + 5 * HOUR + 600_100, "r0", 5);
    let b = act_at(T0 + 5 * HOUR + 600_104, "r0", 5);
    write_lines(&t.0.join("acts.jsonl"), None, &[a]);
    fs::write(t.0.join("acts-start.json"), format!("{{\"at\":{}}}", T0)).unwrap();
    write_lines(&t.0.join("engine.log"), None, &[b]);
    hours(&t.0, now);
    assert_eq!(
        read_total(&t.0, 3.0, now as f64).to_vec(),
        vec![1.0, 5.0, 0.0, 0.0]
    );
}

#[test]
fn both_logs_parity_history_hour_lines_equal_the_node_lines() {
    let t = tmp();
    copy_dir(&both().join("input"), &t.0);
    let now = T0 + 12 * HOUR + 30 * 60_000;
    let got: Vec<String> = run(&t.0, now, &args("history-hours"))
        .iter()
        .map(|l| l.trim_end().to_string())
        .collect();
    let want = text_lines(&both().join("expected-hours.jsonl"));
    assert_eq!(got, want);
    // Hours no log holds say so and carry no light.
    assert!(got.iter().any(|l| l.ends_with("\"missing\":true}")));
    assert!(got.iter().any(|l| l.ends_with("\"light\":4}")));
}

#[test]
fn an_hour_whose_newest_line_has_no_light_is_written_again_once() {
    let t = tmp();
    copy_dir(&both().join("input"), &t.0);
    let now = T0 + 12 * HOUR + 30 * 60_000;
    run(&t.0, now, &args("history-hours"));
    // Take the light field off the lines of hour 08, as an older engine wrote them.
    let file = t.0.join("results.jsonl");
    let old = fs::read_to_string(&file).unwrap().replace(
        "\"case\":\"2026-12-20T08\",\"ok\":true,\"light\":4}",
        "\"case\":\"2026-12-20T08\",\"ok\":true}",
    );
    fs::write(&file, old).unwrap();
    let again = run(&t.0, now + 1000, &args("history-hours"));
    assert_eq!(again.len(), 1);
    assert!(again[0].contains("2026-12-20T08") && again[0].ends_with("\"light\":4}\n"));
    assert!(run(&t.0, now + 2000, &args("history-hours")).is_empty());
}
