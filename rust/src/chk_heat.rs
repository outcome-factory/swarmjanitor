//! The hourly `memory-heat-ends` check of `results.jsonl`: each memory-hot spell that ended since the last reading,
//! planted (a spell line that says `"planted":true`) and real, must have lasted at most 5 minutes, and no spell
//! kept in `rust-spell.json` may be older than that. One line:
//! `{"at","check":"memory-heat-ends","ok","spells","planted","longestSec"}` through `fullpass::append_line`, the one
//! writer of the file. Counts and seconds only. It reads `rust.log`, `engine.log` and `rust-spell.json`.

use crate::before::{date_parse, read_log};
use crate::fullpass::{append_line, FILE};
use crate::json::{self, Json};
use crate::log::{iso, json_string};
use std::path::Path;

/// A spell must end within this many seconds.
pub const LIMIT_SEC: i64 = 300;
const HOUR_MS: i64 = 60 * 60_000;
const CHECK: &str = "memory-heat-ends";

/// Spells that ended in `(from, to]`, as `(seconds, planted)`.
pub fn spells_between(lines: &[Json], from: i64, to: i64) -> Vec<(i64, bool)> {
    let mut out = Vec::new();
    for l in lines {
        let Some(s) = l.get("memorySpell") else {
            continue;
        };
        let t = |k: &str| s.get(k).and_then(Json::as_str).map(date_parse);
        let (Some(a), Some(b)) = (t("start"), t("end")) else {
            continue;
        };
        if !a.is_finite() || !b.is_finite() || b <= from as f64 || b > to as f64 {
            continue;
        }
        let planted = s.get("planted").and_then(Json::as_bool) == Some(true);
        out.push((((b - a) / 1000.0).round() as i64, planted));
    }
    out
}

/// The time of the newest reading of this check in the file.
fn last_reading(dir: &Path) -> Option<i64> {
    read_log(&dir.join(FILE))
        .iter()
        .filter(|r| r.get("check").and_then(Json::as_str) == Some(CHECK))
        .filter_map(|r| r.get("at").and_then(Json::as_str).map(date_parse))
        .filter(|t| t.is_finite())
        .fold(None, |m: Option<i64>, t| {
            Some(m.map_or(t as i64, |m| m.max(t as i64)))
        })
}

/// The seconds an open spell has lasted at `now`, from its kept file.
fn open_sec(dir: &Path, now: i64) -> Option<i64> {
    let v = json::parse(&std::fs::read_to_string(dir.join("rust-spell.json")).ok()?)?;
    let start = date_parse(v.get("start")?.as_str()?);
    start
        .is_finite()
        .then_some(((now as f64 - start) / 1000.0) as i64)
}

/// The line for the given spells and open age, with its newline.
pub fn render(now: i64, spells: &[(i64, bool)], open: Option<i64>) -> String {
    let longest = spells.iter().map(|s| s.0).chain(open).max().unwrap_or(0);
    let ok = longest <= LIMIT_SEC;
    let mut out = String::from("{\"at\":");
    json_string(&iso(now), &mut out);
    out.push_str(&format!(
        ",\"check\":\"{CHECK}\",\"ok\":{ok},\"spells\":{},\"planted\":{},\"longestSec\":{longest}}}\n",
        spells.len(),
        spells.iter().filter(|s| s.1).count()
    ));
    out
}

/// Runs the check when an hour has passed since the last reading (or `--now` is given); gives the lines written.
pub fn run(dir: &Path, now: i64, args: &[String]) -> Vec<String> {
    let last = last_reading(dir);
    if !args.iter().any(|a| a == "--now") && last.is_some_and(|l| (0..HOUR_MS).contains(&(now - l)))
    {
        return Vec::new();
    }
    let from = last.unwrap_or(now - HOUR_MS);
    let mut lines = read_log(&dir.join("rust.log"));
    lines.extend(read_log(&dir.join("engine.log")));
    let line = render(now, &spells_between(&lines, from, now), open_sec(dir, now));
    append_line(dir, &line);
    vec![line]
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_798_156_800_000;

    fn temp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sj-heat-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn spell(start: i64, end: i64, planted: bool) -> String {
        format!(
            "{{\"at\":\"{}\",\"memorySpell\":{{\"start\":\"{}\",\"end\":\"{}\"{}}}}}\n",
            iso(end),
            iso(start),
            iso(end),
            if planted { ",\"planted\":true" } else { "" }
        )
    }

    #[test]
    fn a_planted_spell_that_ends_within_five_minutes_is_ok() {
        let d = temp("ok");
        let now = T0 + 2 * HOUR_MS;
        std::fs::write(
            d.join("rust.log"),
            spell(now - 400_000, now - 100_000, true),
        )
        .unwrap();
        let out = run(&d, now, &[]);
        assert!(out[0].contains("\"check\":\"memory-heat-ends\",\"ok\":true,\"spells\":1,\"planted\":1,\"longestSec\":300}"));
        assert_eq!(std::fs::read_to_string(d.join(FILE)).unwrap(), out[0]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_spell_over_five_minutes_or_still_open_is_not_ok() {
        let d = temp("long");
        let now = T0 + 2 * HOUR_MS;
        std::fs::write(
            d.join("rust.log"),
            spell(now - 700_000, now - 100_000, false),
        )
        .unwrap();
        assert!(run(&d, now, &[])[0].contains("\"ok\":false"));
        let e = temp("open");
        std::fs::write(
            e.join("rust-spell.json"),
            format!("{{\"start\":\"{}\"}}", iso(now - 301_000)),
        )
        .unwrap();
        assert!(run(&e, now, &[])[0].contains("\"ok\":false,\"spells\":0"));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&e);
    }

    #[test]
    fn a_reading_is_written_once_an_hour_and_counts_each_spell_once() {
        let d = temp("hour");
        let now = T0 + 2 * HOUR_MS;
        std::fs::write(
            d.join("rust.log"),
            spell(now - 200_000, now - 100_000, false),
        )
        .unwrap();
        assert_eq!(run(&d, now, &[]).len(), 1);
        assert!(run(&d, now + 1000, &[]).is_empty());
        let next = run(&d, now + HOUR_MS, &[]);
        assert!(next[0].contains("\"spells\":0"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
