//! The hourly `planted-kept` line of `results.jsonl`, written by the Rust engine (the Node canary idles while Rust
//! cleans, `src/daemon.mjs`). Each hour the engine plants three items it must keep in its own test folder
//! (`planted-kept/` in the settings folder): a live folder (holding the engine's own process id), a recent folder (a
//! file written now) and a live process (the engine itself). It then looks at them again and adds
//! `{"at","check":"planted-kept","engine":"rust","planted","lost","update","hot"}` through `fullpass::append_line`, and
//! `"fault":true` when `lost` is above 0. Counts only. The hour is read from the last such line in the file, so a
//! restart neither skips nor doubles an hour. `update` is true when an `update` line of the update job came after
//! the last line, `hot` when the loop saw the Mac hot since then. It touches no real item.

use crate::fullpass::{append_line, tail, FILE};
use crate::log::{iso, json_string};
use std::path::{Path, PathBuf};

/// The gap between two lines.
pub const EVERY_MS: i64 = 60 * 60_000;
/// The test folder inside the settings folder.
pub const FOLDER: &str = "planted-kept";

/// The `at` of the last Rust line of the check (a `back` line is no check), and whether an `update` line follows it.
pub fn last_line(text: &str) -> (Option<i64>, bool) {
    let at_of = |l: &str| {
        let rest = &l[l.find("\"at\":\"")? + 6..];
        crate::cli::parse_iso(&rest[..rest.find('"')?])
    };
    let mut last = None;
    let mut update = false;
    for l in text.lines() {
        if l.contains("\"check\":\"planted-kept\"")
            && l.contains("\"engine\":\"rust\"")
            && !l.contains("\"back\":")
        {
            last = at_of(l);
            update = false;
        } else if l.contains("\"check\":\"update\"") && last.is_some() {
            update = true;
        }
    }
    (last, update)
}

/// The line for one check, with its newline.
pub fn render(at_ms: i64, planted: usize, lost: usize, update: bool, hot: bool) -> String {
    let mut out = String::from("{\"at\":");
    json_string(&iso(at_ms), &mut out);
    out.push_str(&format!(
        ",\"check\":\"planted-kept\",\"engine\":\"rust\",\"planted\":{planted},\"lost\":{lost},\"update\":{update},\"hot\":{hot}"
    ));
    if lost > 0 {
        out.push_str(",\"fault\":true");
    }
    out.push_str("}\n");
    out
}

/// The planted items of one run.
pub struct Items {
    pub live: PathBuf,
    pub recent: PathBuf,
    pub pid: i32,
}

fn plant(dir: &Path, pid: i32) -> Option<Items> {
    let base = dir.join(FOLDER);
    let (live, recent) = (base.join("live"), base.join("recent"));
    std::fs::create_dir_all(&live).ok()?;
    std::fs::create_dir_all(&recent).ok()?;
    // Each file goes through the state writer, so the folder's time is now.
    for (folder, text) in [(&live, pid.to_string()), (&recent, String::from("now"))] {
        crate::replace::replace(&folder.join("mark"), |w| {
            std::io::Write::write_all(w, text.as_bytes())
        })
        .ok()?;
    }
    Some(Items { live, recent, pid })
}

/// How many of the three items are gone.
fn lost(items: &Items, alive: &dyn Fn(i32) -> bool) -> usize {
    usize::from(!items.live.join("mark").is_file())
        + usize::from(!items.recent.join("mark").is_file())
        + usize::from(!alive(items.pid))
}

/// Runs the check when an hour has passed since the last line: plants, calls `between` (the engine's own work in the
/// test folder; nothing in the loop) and writes one line. Gives the line written, or `None` when it is not due.
pub fn check(
    dir: &Path,
    now: i64,
    pid: i32,
    hot: bool,
    alive: &dyn Fn(i32) -> bool,
    between: &dyn Fn(&Items),
) -> Option<String> {
    let (last, update) = last_line(&tail(&dir.join(FILE)));
    if last.is_some_and(|l| (0..EVERY_MS).contains(&(now - l))) {
        return None;
    }
    // A folder that cannot be planted counts all three as lost, a fault and not a silent gap.
    let n = match plant(dir, pid) {
        Some(items) => {
            between(&items);
            lost(&items, alive)
        }
        None => 3,
    };
    let line = render(now, 3, n, update, hot);
    append_line(dir, &line);
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sj-pk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    const T0: i64 = 1_798_156_800_000;

    #[test]
    fn a_kept_item_gives_one_line_with_nothing_lost() {
        let d = temp("kept");
        let line = check(&d, T0, 7, false, &|_| true, &|_| {}).unwrap();
        let text = std::fs::read_to_string(d.join(FILE)).unwrap();
        assert_eq!(text, line);
        assert_eq!(text.lines().count(), 1);
        assert!(text.contains("\"planted\":3,\"lost\":0,\"update\":false,\"hot\":false}"));
        assert!(!text.contains("fault"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_planted_item_the_engine_removes_is_lost_and_a_fault() {
        let d = temp("lost");
        let line = check(&d, T0, 7, true, &|_| true, &|i| {
            std::fs::remove_dir_all(&i.recent).unwrap();
        })
        .unwrap();
        assert!(line.contains("\"lost\":1"));
        assert!(line.contains("\"hot\":true"));
        assert!(line.ends_with(",\"fault\":true}\n"));
        let gone = check(&d, T0 + EVERY_MS, 7, false, &|_| false, &|_| {}).unwrap();
        assert!(gone.contains("\"lost\":1"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_run_after_a_restart_inside_the_hour_writes_nothing() {
        let d = temp("hour");
        assert!(check(&d, T0, 7, false, &|_| true, &|_| {}).is_some());
        assert!(check(&d, T0 + EVERY_MS - 1, 8, false, &|_| true, &|_| {}).is_none());
        assert!(check(&d, T0 + EVERY_MS, 8, false, &|_| true, &|_| {}).is_some());
        let text = std::fs::read_to_string(d.join(FILE)).unwrap();
        assert_eq!(text.lines().count(), 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_update_line_after_the_last_check_sets_update() {
        let d = temp("update");
        check(&d, T0, 7, false, &|_| true, &|_| {});
        append_line(
            &d,
            "{\"at\":\"2026-12-25T00:10:00.000Z\",\"check\":\"update\",\"engine\":\"rust\",\"commit\":\"x\",\"asked\":false}\n",
        );
        let line = check(&d, T0 + EVERY_MS, 7, false, &|_| true, &|_| {}).unwrap();
        assert!(line.contains("\"update\":true"));
        let line = check(&d, T0 + 2 * EVERY_MS, 7, false, &|_| true, &|_| {}).unwrap();
        assert!(line.contains("\"update\":false"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
