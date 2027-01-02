//! The daily `live-rules` line of `results.jsonl`, written by the Rust engine beside its loop. Once a day it plants a
//! finished item and a live item for each rule of `src/facts.json` in its own `live-rules/` folder of the settings
//! folder, lets `between` (the loop's own work, nothing here) run, looks at the items again and adds
//! `{"at","check":"live-rules","ok"}` through `fullpass::append_line`. `ok` is false when a rule has no caller in the
//! running loop (`rulejudge::not_ported`), when an item could not be planted, or when a planted live item is gone.
//! Counts and booleans only. The day is read from the last such line in the file, so a restart neither skips nor
//! doubles a day. It touches no real item.

use crate::fullpass::{append_line, tail, FILE};
use crate::log::{iso, json_string};
use std::path::Path;

/// The gap between two lines.
pub const EVERY_MS: i64 = 24 * 60 * 60_000;
/// The test folder inside the settings folder.
pub const FOLDER: &str = "live-rules";

/// The `at` of the last line of the check.
pub fn last_at(text: &str) -> Option<i64> {
    text.lines()
        .rev()
        .find(|l| l.contains("\"check\":\"live-rules\""))
        .and_then(|l| {
            let rest = &l[l.find("\"at\":\"")? + 6..];
            crate::cli::parse_iso(&rest[..rest.find('"')?])
        })
}

/// The line for one check, with its newline.
pub fn render(at_ms: i64, ok: bool) -> String {
    let mut out = String::from("{\"at\":");
    json_string(&iso(at_ms), &mut out);
    out.push_str(&format!(",\"check\":\"live-rules\",\"ok\":{ok}}}\n"));
    out
}

/// A name that stays one folder name: anything but letters, digits, dot and dash becomes a dash.
fn safe(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// Plants a finished and a live item for each rule; the rules whose items could not be planted are counted as lost.
fn plant(dir: &Path, rules: &[&str]) -> usize {
    let mut failed = 0;
    for r in rules {
        let base = dir.join(FOLDER).join(safe(r));
        for kind in ["finished", "live"] {
            let item = base.join(kind);
            let done = std::fs::create_dir_all(&item).is_ok()
                && crate::replace::replace(&item.join("mark"), |w| {
                    std::io::Write::write_all(w, kind.as_bytes())
                })
                .is_ok();
            if !done {
                failed += 1;
            }
        }
    }
    failed
}

/// How many live items are gone.
fn live_lost(dir: &Path, rules: &[&str]) -> usize {
    rules
        .iter()
        .filter(|r| !dir.join(FOLDER).join(safe(r)).join("live/mark").is_file())
        .count()
}

/// Runs the check when a day has passed since the last line: plants, calls `between`, writes one line. `rules` are all
/// rules of the facts, `no_caller` those the running loop never asks. Gives the line written, or `None` when it is
/// not due.
pub fn check(
    dir: &Path,
    now: i64,
    rules: &[&str],
    no_caller: &[&str],
    between: &dyn Fn(&Path),
) -> Option<String> {
    if last_at(&tail(&dir.join(FILE))).is_some_and(|l| (0..EVERY_MS).contains(&(now - l))) {
        return None;
    }
    let failed = plant(dir, rules);
    between(&dir.join(FOLDER));
    let ok = no_caller.is_empty() && failed == 0 && live_lost(dir, rules) == 0;
    let line = render(now, ok);
    append_line(dir, &line);
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_798_156_800_000;
    const RULES: [&str; 3] = ["alpha-rule", "beta-rule", "gamma-rule"];

    fn temp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sj-lr-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn every_rule_with_a_caller_and_its_live_item_kept_gives_ok_true() {
        let d = temp("ok");
        let line = check(&d, T0, &RULES, &[], &|_| {}).unwrap();
        assert!(line.ends_with("\"check\":\"live-rules\",\"ok\":true}\n"));
        assert_eq!(std::fs::read_to_string(d.join(FILE)).unwrap(), line);
        for r in RULES {
            assert!(d.join(FOLDER).join(r).join("finished/mark").is_file());
            assert!(d.join(FOLDER).join(r).join("live/mark").is_file());
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_rule_with_no_caller_in_the_loop_records_ok_false() {
        let d = temp("nocaller");
        let line = check(&d, T0, &RULES, &["beta-rule"], &|_| {}).unwrap();
        assert!(line.contains("\"ok\":false"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_live_item_the_engine_removes_records_ok_false() {
        let d = temp("lost");
        let line = check(&d, T0, &RULES, &[], &|base| {
            std::fs::remove_dir_all(base.join("gamma-rule/live")).unwrap();
        })
        .unwrap();
        assert!(line.contains("\"ok\":false"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_facts_leave_exactly_the_named_rules_without_a_caller() {
        let mut missing = crate::rulejudge::not_ported();
        missing.sort();
        assert_eq!(missing, crate::foldrules::NOT_ASKED);
    }

    #[test]
    fn a_restart_inside_the_day_writes_nothing_and_the_next_day_writes_one() {
        let d = temp("day");
        assert!(check(&d, T0, &RULES, &[], &|_| {}).is_some());
        assert!(check(&d, T0 + EVERY_MS - 1, &RULES, &[], &|_| {}).is_none());
        assert!(check(&d, T0 + EVERY_MS, &RULES, &[], &|_| {}).is_some());
        assert_eq!(
            std::fs::read_to_string(d.join(FILE))
                .unwrap()
                .lines()
                .count(),
            2
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
