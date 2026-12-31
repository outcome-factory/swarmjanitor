//! The hourly `removals` check of `results.jsonl` for the Rust engine (the meaning is that of `src/results.mjs`): ten
//! minutes after each removed folder and each ended program, was the thing used again? Each hour adds
//! `{"at","check":"removals","engine":"rust","n","stops"}`: `n` the removals and stops looked at again in the hour,
//! `stops` how many were programs. Each one that came back adds `{"check":"removals","engine":"rust","fault":true,
//! "rule","item","backSec"}` with `item` `folder` or `program`. It holds counts and rule names only, never a path.
//!
//! A folder that is there again and made or changed at or after its removal is a fault. A program whose command runs
//! again, started after the stop, is a fault only when its parent is a live process that is not launchd (process 1):
//! a start by launchd's own schedule is no fault.
//!
//! The look is one look at the due time (10 minutes after the act), never a watch in between, so it reads the process
//! list only when an ended program is due. The waiting items and the hour's counts are kept in `rust-removals.json`
//! (through `replace`), so a restart loses no removal that waits for its second look. At most `MAX` wait; the oldest
//! leave first.

use crate::fullpass::append_line;
use crate::json::{self, Json};
use crate::log::{iso, json_string};
use crate::types::Process;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The state file, in the settings folder.
pub const FILE: &str = "rust-removals.json";
/// How long after an act the second look is taken.
pub const AFTER_MS: i64 = 10 * 60_000;
/// The gap between two hourly lines.
pub const EVERY_MS: i64 = 60 * 60_000;
/// The most items that wait for their look.
pub const MAX: usize = 2000;

/// One removal or stop waiting for its second look.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub stop: bool,
    pub at: i64,
    pub rule: String,
    /// The folder's path, or the program's command.
    pub key: String,
}

pub struct Watch {
    dir: PathBuf,
    pending: Vec<Entry>,
    n: u64,
    stops: u64,
    hour_at: i64,
}

impl Watch {
    /// The watch over the settings folder `dir`, with what the state file kept; a file that is missing or unreadable
    /// starts an empty watch whose hour began at `now`.
    pub fn open(dir: &Path, now: i64) -> Watch {
        let saved = std::fs::read_to_string(dir.join(FILE))
            .ok()
            .and_then(|t| json::parse(&t));
        let num = |k: &str| saved.as_ref().and_then(|s| s.get(k)).and_then(Json::as_int);
        let mut pending = Vec::new();
        if let Some(list) = saved.as_ref().and_then(|s| s.get("pending")) {
            for e in list.arr() {
                let (Some(at), Some(rule), Some(key)) = (
                    e.get("at").and_then(Json::as_int),
                    e.get("rule").and_then(Json::as_str),
                    e.get("key").and_then(Json::as_str),
                ) else {
                    continue;
                };
                pending.push(Entry {
                    stop: e.get("stop").is_some_and(Json::is_true),
                    at,
                    rule: rule.to_string(),
                    key: key.to_string(),
                });
            }
        }
        Watch {
            dir: dir.to_path_buf(),
            pending,
            n: num("n").unwrap_or(0).max(0) as u64,
            stops: num("stops").unwrap_or(0).max(0) as u64,
            // A saved hour in the future (the clock was set back) is not kept.
            hour_at: num("hourAt").filter(|t| *t <= now).unwrap_or(now),
        }
    }

    /// Notes one act that was done: `stop` for an ended program (`key` its command), else a removed folder (`key` its path).
    pub fn add(&mut self, stop: bool, key: &str, rule: &str, at: i64) {
        self.pending.push(Entry {
            stop,
            at,
            rule: rule.to_string(),
            key: key.to_string(),
        });
        if self.pending.len() > MAX {
            let over = self.pending.len() - MAX;
            self.pending.drain(..over);
        }
        self.save();
    }

    /// How many items wait.
    pub fn waiting(&self) -> usize {
        self.pending.len()
    }

    /// Takes the second look of each item whose time has come, then writes the hourly line when an hour has passed.
    /// `processes` gives the process list with full command lines, asked only when an ended program is due.
    /// `folder_back(path, since)` says whether a folder is at `path` again, made or changed at or after `since`.
    pub fn look(
        &mut self,
        now: i64,
        processes: &mut dyn FnMut() -> Vec<Process>,
        folder_back: &dyn Fn(&str, i64) -> bool,
    ) {
        let mut changed = false;
        if self.pending.iter().any(|e| now - e.at >= AFTER_MS) {
            let list = if self
                .pending
                .iter()
                .any(|e| e.stop && now - e.at >= AFTER_MS)
            {
                processes()
            } else {
                Vec::new()
            };
            let mut keep = Vec::new();
            for e in std::mem::take(&mut self.pending) {
                if now - e.at < AFTER_MS {
                    keep.push(e);
                    continue;
                }
                self.n += 1;
                if e.stop {
                    self.stops += 1;
                }
                let fault = if e.stop {
                    started_again(&e, &list)
                } else {
                    folder_back(&e.key, e.at)
                };
                if fault {
                    append_line(&self.dir, &fault_line(now, &e));
                }
            }
            self.pending = keep;
            changed = true;
        }
        if now - self.hour_at >= EVERY_MS {
            append_line(&self.dir, &hour_line(now, self.n, self.stops));
            self.n = 0;
            self.stops = 0;
            self.hour_at = now;
            changed = true;
        }
        if changed {
            self.save();
        }
    }

    fn save(&self) {
        let mut out = format!(
            "{{\"hourAt\":{},\"n\":{},\"stops\":{},\"pending\":[",
            self.hour_at, self.n, self.stops
        );
        for (i, e) in self.pending.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&format!("{{\"stop\":{},\"at\":{},\"rule\":", e.stop, e.at));
            json_string(&e.rule, &mut out);
            out.push_str(",\"key\":");
            json_string(&e.key, &mut out);
            out.push('}');
        }
        out.push_str("]}\n");
        let _ = crate::replace::replace(&self.dir.join(FILE), |w| {
            std::io::Write::write_all(w, out.as_bytes())
        });
    }
}

/// Whether an ended program runs again by its owner: its command is in the list, started after the stop, and its
/// parent is alive and is not launchd.
fn started_again(e: &Entry, list: &[Process]) -> bool {
    list.iter()
        .filter(|p| p.command == e.key && p.started_ms >= e.at)
        .any(|p| p.ppid > 1 && list.iter().any(|q| q.pid == p.ppid))
}

/// Whether a folder is at `path` again, made or changed at or after `since` (ms).
pub fn folder_back(path: &str, since: i64) -> bool {
    let Ok(m) = std::fs::symlink_metadata(path) else {
        return false;
    };
    let ms = |s: i64, ns: i64| s * 1000 + ns / 1_000_000;
    let mut newest = ms(m.mtime(), m.mtime_nsec()).max(ms(m.ctime(), m.ctime_nsec()));
    if let Ok(t) = m.created() {
        if let Ok(d) = t.duration_since(std::time::UNIX_EPOCH) {
            newest = newest.max(d.as_millis() as i64);
        }
    }
    m.is_dir() && newest >= since
}

fn head(at_ms: i64) -> String {
    let mut out = String::from("{\"at\":");
    json_string(&iso(at_ms), &mut out);
    out.push_str(",\"check\":\"removals\",\"engine\":\"rust\"");
    out
}

/// The hourly line, with its newline.
pub fn hour_line(at_ms: i64, n: u64, stops: u64) -> String {
    format!("{},\"n\":{n},\"stops\":{stops}}}\n", head(at_ms))
}

/// The line of one item that came back, with its newline.
pub fn fault_line(at_ms: i64, e: &Entry) -> String {
    let mut out = head(at_ms);
    out.push_str(",\"fault\":true,\"rule\":");
    json_string(&e.rule, &mut out);
    out.push_str(if e.stop {
        ",\"item\":\"program\""
    } else {
        ",\"item\":\"folder\""
    });
    out.push_str(&format!(
        ",\"backSec\":{}}}\n",
        ((at_ms - e.at) / 1000).max(0)
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_798_156_800_000;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sj-rc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn proc(pid: i32, ppid: i32, command: &str, started_ms: i64) -> Process {
        Process {
            pid,
            ppid,
            uid: 501,
            started_ms,
            footprint_kb: 0,
            cpu_ms: 0,
            stopped: false,
            command: command.to_string(),
        }
    }
    fn results(d: &Path) -> String {
        std::fs::read_to_string(d.join(crate::fullpass::FILE)).unwrap_or_default()
    }

    #[test]
    fn a_folder_that_came_back_is_named_and_one_that_did_not_is_not() {
        let d = temp("folder");
        let back = d.join("back");
        let gone = d.join("gone");
        let mut w = Watch::open(&d, T0);
        w.add(false, back.to_str().unwrap(), "node_modules", T0);
        w.add(false, gone.to_str().unwrap(), "build-cache", T0);
        // The first folder is made again after its removal; the second never is.
        std::fs::create_dir_all(&back).unwrap();
        let is_there = |p: &str, _| Path::new(p).is_dir();
        w.look(T0 + AFTER_MS - 1, &mut Vec::new, &is_there);
        assert_eq!(w.waiting(), 2, "not due yet");
        w.look(T0 + AFTER_MS, &mut Vec::new, &is_there);
        assert_eq!(w.waiting(), 0);
        let text = results(&d);
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.contains("\"fault\":true,\"rule\":\"node_modules\",\"item\":\"folder\""));
        assert!(!text.contains("build-cache"));
        assert!(!text.contains(d.to_str().unwrap()), "no path in the file");
        w.look(T0 + EVERY_MS, &mut Vec::new, &is_there);
        let text = results(&d);
        assert!(text.contains("\"check\":\"removals\",\"engine\":\"rust\",\"n\":2,\"stops\":0}"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_program_started_by_its_owner_is_a_fault_and_one_started_by_launchd_is_not() {
        let d = temp("stop");
        let mut w = Watch::open(&d, T0);
        w.add(true, "/bin/mine", "orphan-server", T0);
        w.add(true, "/bin/sched", "orphan-server", T0);
        w.add(true, "/bin/away", "orphan-server", T0);
        let mut list = || {
            vec![
                proc(40, 7, "/bin/mine", T0 + 5_000),
                proc(7, 1, "/bin/shell", T0 - 9_000),
                proc(41, 1, "/bin/sched", T0 + 5_000),
                // Older than the stop: a program that was never ended is no return.
                proc(42, 7, "/bin/away", T0 - 1),
            ]
        };
        w.look(T0 + AFTER_MS, &mut list, &|_, _| false);
        let text = results(&d);
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.contains("\"fault\":true,\"rule\":\"orphan-server\",\"item\":\"program\""));
        assert!(!text.contains("/bin/"));
        w.look(T0 + EVERY_MS, &mut Vec::new, &|_, _| false);
        assert!(results(&d).contains("\"n\":3,\"stops\":3}"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_restart_loses_no_item_that_waits_and_no_count_of_the_hour() {
        let d = temp("restart");
        let mut w = Watch::open(&d, T0);
        w.add(false, "/x/one", "r1", T0);
        w.add(true, "/bin/two", "r2", T0 + AFTER_MS);
        drop(w);
        let mut w = Watch::open(&d, T0 + 60_000);
        assert_eq!(w.waiting(), 2);
        // Only the first is due; it came back.
        w.look(T0 + AFTER_MS + 1_000, &mut Vec::new, &|_, _| true);
        assert!(results(&d).contains("\"rule\":\"r1\""));
        assert_eq!(w.waiting(), 1);
        drop(w);
        // A second restart still holds the one waiting and the count of the one looked at.
        let w = Watch::open(&d, T0 + AFTER_MS + 2_000);
        assert_eq!(w.waiting(), 1);
        assert_eq!((w.n, w.stops), (1, 0));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_hour_line_comes_once_an_hour_with_no_item() {
        let d = temp("hour");
        let mut w = Watch::open(&d, T0);
        w.look(T0 + EVERY_MS - 1, &mut Vec::new, &|_, _| false);
        assert_eq!(results(&d), "");
        w.look(T0 + EVERY_MS, &mut Vec::new, &|_, _| false);
        w.look(T0 + EVERY_MS + 1_000, &mut Vec::new, &|_, _| false);
        let text = results(&d);
        assert_eq!(text.lines().count(), 1);
        assert!(text.ends_with("\"n\":0,\"stops\":0}\n"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_folder_made_before_its_removal_is_not_back() {
        let d = temp("old");
        std::fs::create_dir_all(d.join("f")).unwrap();
        assert!(!folder_back(d.join("f").to_str().unwrap(), i64::MAX / 2));
        assert!(folder_back(d.join("f").to_str().unwrap(), 0));
        assert!(!folder_back(d.join("nope").to_str().unwrap(), 0));
        let _ = std::fs::remove_dir_all(&d);
    }
}
