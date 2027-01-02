//! The `day-runs` check: one reading an hour that says whether the installed Rust engine finished a cleaning pass in
//! that hour. `{"at","check":"day-runs","ok"}` is added to `results.jsonl` through `fullpass::append_line`.
//!
//! A pass counts as finished when a `full-pass` line of the Rust engine with no `fault` has a time in the hour before
//! `now` (the engine writes one line at the end of each full walk). An hour with no such line adds `"ok":false`. A run
//! that finds a `day-runs` line under `MIN_GAP_MS` old adds nothing, so a restart of the hourly job never doubles an
//! hour. The check reads the end of the file only and touches nothing else.

use crate::cli::parse_iso;
use crate::fullpass::{append_line, tail, FILE};
use crate::json::{self, Json};
use crate::log::{iso, json_string};
use std::path::Path;

const HOUR_MS: i64 = 3_600_000;
/// An hourly job that starts a little early must still write its hour.
const MIN_GAP_MS: i64 = 55 * 60_000;

/// The time of a line in ms, when it has one.
fn time_of(l: &Json) -> Option<i64> {
    parse_iso(l.get("at")?.as_str()?)
}

/// The line for an hour, with its newline.
pub fn render(at_ms: i64, ok: bool) -> String {
    let mut out = String::from("{\"at\":");
    json_string(&iso(at_ms), &mut out);
    out.push_str(&format!(",\"check\":\"day-runs\",\"ok\":{ok}}}\n"));
    out
}

/// Whether a finished pass of the Rust engine lies in the hour before `now`, and the time of the last `day-runs`
/// line, from the text of the end of the file.
pub fn read(text: &str, now: i64) -> (bool, Option<i64>) {
    let mut finished = false;
    let mut last: Option<i64> = None;
    for l in text.lines() {
        let Some(v) = json::parse(l) else { continue };
        let Some(t) = time_of(&v) else { continue };
        match v.get("check").and_then(Json::as_str) {
            Some("full-pass")
                if v.get("engine").and_then(Json::as_str) == Some("rust")
                    && v.get("fault").and_then(Json::as_bool) != Some(true)
                    && t > now - HOUR_MS
                    && t <= now =>
            {
                finished = true;
            }
            Some("day-runs") => last = Some(last.map_or(t, |m| m.max(t))),
            _ => {}
        }
    }
    (finished, last)
}

/// Runs the check: the line it wrote (empty when an hour is written already).
pub fn run(dir: &Path, now: i64) -> Vec<String> {
    let (ok, last) = read(&tail(&dir.join(FILE)), now);
    if last.is_some_and(|t| now - t < MIN_GAP_MS) {
        return Vec::new();
    }
    let line = render(now, ok);
    append_line(dir, &line);
    vec![line]
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_798_113_630_500;

    fn pass(at: i64, extra: &str) -> String {
        format!(
            "{{\"at\":\"{}\",\"check\":\"full-pass\",\"engine\":\"rust\",\"mb\":2.5{extra}}}\n",
            iso(at)
        )
    }

    #[test]
    fn a_finished_pass_in_the_hour_is_ok() {
        assert!(read(&pass(NOW - 10 * 60_000, ""), NOW).0);
    }

    #[test]
    fn an_hour_with_no_pass_or_only_old_or_failed_ones_is_not_ok() {
        assert!(!read("", NOW).0);
        assert!(!read(&pass(NOW - HOUR_MS - 1, ""), NOW).0);
        assert!(!read(&pass(NOW - 60_000, ",\"fault\":true"), NOW).0);
        let node = pass(NOW - 60_000, "").replace("rust", "node");
        assert!(!read(&node, NOW).0);
    }

    #[test]
    fn the_line_has_three_fields() {
        let l = render(NOW, false);
        assert!(l.contains("\"check\":\"day-runs\",\"ok\":false}\n"));
    }

    #[test]
    fn a_run_writes_one_line_an_hour_and_false_when_no_pass_finished() {
        let dir = std::env::temp_dir().join(format!("sj-dayruns-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let first = run(&dir, NOW);
        assert_eq!(first.len(), 1);
        assert!(first[0].contains("\"ok\":false"));
        assert!(run(&dir, NOW + 60_000).is_empty());
        append_line(&dir, &pass(NOW + HOUR_MS, ""));
        let next = run(&dir, NOW + HOUR_MS + 1_000);
        assert!(next[0].contains("\"ok\":true"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
