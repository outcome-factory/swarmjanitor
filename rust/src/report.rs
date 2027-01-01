//! `rust-report.json`: what the Rust engine says about itself each turn, so the two engines can be compared side by
//! side with the programs each one starts. One small JSON object, rewritten each turn in the settings folder. It holds
//! numbers, and the item of each verdict that differs. The engine writes other files (state files, logs, removals) but
//! never a Node state file.
//!
//! Fields: `footprintBytes` and `peakFootprintBytes` (physical footprint, `docs/rust.md` "How to measure"; on a system
//! with no `proc_pid_rusage` the peak resident size stands in and `footprintSource` says `rss`), `cpuMs` (user plus
//! system time of this process), `programsStarted` (programs this process has started: each git program that
//! `gitcli.rs` starts, counted by `count_program`), `acts` (acts this process has done: each folder `clean.rs` removed
//! and each process it ended, paused, slowed or resumed, counted by `count_act`), `differs` (verdicts that differ
//! from the one the Node engine stored for the same unchanged folder; `diffs` lists them, item and both verdicts and
//! reasons) and `overBar` (peak footprint above the 5 MB bar).

use crate::consts::{MEMORY_BAR_BYTES, VERSION};
use crate::log::{iso, json_string};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Mutex;

/// The report as it was last written at a turn's end, and when any report was last written: the walk rests between its
/// slices, and one first walk takes much longer than an hour, so the rest refreshes the file from these (`refresh`).
static LAST: Mutex<Option<Report>> = Mutex::new(None);
static LAST_AT_MS: AtomicI64 = AtomicI64::new(0);
/// Acts done and programs started by this process since it began: the cleaner and the git reader count into these, and
/// `write` adds them to the fields of the report it writes.
static ACTS: AtomicU64 = AtomicU64::new(0);
static PROGRAMS: AtomicU64 = AtomicU64::new(0);

/// Counts one act the engine did (a folder removed, a process ended or held).
pub fn count_act() {
    ACTS.fetch_add(1, Ordering::Relaxed);
}

/// The acts counted so far by this process.
pub fn acts_counted() -> u64 {
    ACTS.load(Ordering::Relaxed)
}

/// Counts one program the engine started (git, through `gitcli.rs`).
pub fn count_program() {
    PROGRAMS.fetch_add(1, Ordering::Relaxed);
}

/// The programs started so far in this process.
pub fn programs_started() -> u64 {
    PROGRAMS.load(Ordering::Relaxed)
}

/// The least time between two refreshes during a walk.
pub const REFRESH_MS: i64 = 10_000;

/// What the engine has counted so far. `acts` and `programs_started` hold counts a caller added by hand; the counters
/// of `count_act` and `count_program` are added on top when the report is written.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    pub turns: u64,
    pub programs_started: u64,
    pub acts: u64,
    /// Verdicts that differ from the Node engine's (`compare`).
    pub differs: u64,
    pub candidates: u64,
    pub asked: u64,
    /// The first `MAX_DIFFS` differences, as they were found.
    pub diffs: Vec<Diff>,
}

/// How many differences the report lists; `differs` still counts every one.
pub const MAX_DIFFS: usize = 100;

/// One verdict that differs: the item, and each engine's verdict and reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diff {
    pub item: String,
    pub node_reason: String,
    pub rust_verdict: &'static str,
    pub rust_reason: String,
}

/// What the kernel says about this process at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub footprint: u64,
    pub peak: u64,
    pub from_footprint: bool,
    pub cpu_ms: f64,
}

impl Reading {
    /// Reads this process now: the footprint on a Mac, the peak resident size anywhere else.
    pub fn take() -> Reading {
        let cpu_ms = crate::cpu_ms();
        match crate::footprint_bytes() {
            Some((footprint, peak)) => Reading {
                footprint,
                peak: peak.max(footprint),
                from_footprint: true,
                cpu_ms,
            },
            None => {
                let rss = crate::peak_rss_bytes().max(0) as u64;
                Reading {
                    footprint: rss,
                    peak: rss,
                    from_footprint: false,
                    cpu_ms,
                }
            }
        }
    }
}

impl Report {
    /// Compares the answer of this engine with the keep the Node engine stored for the same folder. Only a folder whose
    /// print is still the one stored with the keep is compared (a changed folder is a new question, not a difference).
    /// Node stores keeps only, so a Node verdict is always `keep`. Gives true when the answers differ.
    pub fn compare(
        &mut self,
        item: &str,
        node: &(String, String),
        answer: &crate::types::Verdict,
        print_now: Option<&str>,
    ) -> bool {
        use crate::types::Verdict;
        if print_now != Some(node.1.as_str()) {
            return false;
        }
        let (verdict, reason) = match answer {
            Verdict::Keep(r) => ("keep", r),
            Verdict::Remove(r) => ("remove", r),
            Verdict::Pause(r) => ("pause", r),
        };
        if verdict == "keep" && *reason == node.0 {
            return false;
        }
        self.differs += 1;
        if self.diffs.len() < MAX_DIFFS {
            self.diffs.push(Diff {
                item: item.to_string(),
                node_reason: node.0.clone(),
                rust_verdict: verdict,
                rust_reason: reason.clone(),
            });
        }
        true
    }

    /// The report text for `reading` at `at_ms`, one line with its newline.
    pub fn render(&self, at_ms: i64, r: &Reading) -> String {
        let (acts, programs_started) = (self.acts, self.programs_started);
        let mut out = String::from("{\"at\":");
        json_string(&iso(at_ms), &mut out);
        out.push_str(",\"engine\":\"rust\",\"version\":");
        json_string(VERSION, &mut out);
        out.push_str(",\"footprintSource\":");
        json_string(if r.from_footprint { "footprint" } else { "rss" }, &mut out);
        out.push_str(&format!(
            ",\"turns\":{},\"footprintBytes\":{},\"peakFootprintBytes\":{},\"cpuMs\":{:.1},\"programsStarted\":{},\"acts\":{},\"differs\":{},\"candidates\":{},\"asked\":{},\"overBar\":{}}}\n",
            self.turns,
            r.footprint,
            r.peak,
            r.cpu_ms,
            programs_started,
            acts,
            self.differs,
            self.candidates,
            self.asked,
            r.peak > MEMORY_BAR_BYTES
        ));
        // The two parts the Node engine's compare line reads: this process, and the programs it started.
        out.truncate(out.len() - 2);
        out.push_str(&format!(
            ",\"own\":{{\"mb\":{:.3},\"cpuMs\":{:.1}}},\"programs\":{{\"mb\":0,\"cpuMs\":0,\"started\":{}}},\"diffs\":[",
            r.peak as f64 / 1_048_576.0,
            r.cpu_ms,
            programs_started
        ));
        for (i, d) in self.diffs.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str("{\"item\":");
            json_string(&d.item, &mut out);
            out.push_str(",\"node\":{\"verdict\":\"keep\",\"reason\":");
            json_string(&d.node_reason, &mut out);
            out.push_str("},\"rust\":{\"verdict\":");
            json_string(d.rust_verdict, &mut out);
            out.push_str(",\"reason\":");
            json_string(&d.rust_reason, &mut out);
            out.push_str("}}");
        }
        out.push_str("]}\n");
        out
    }

    /// Rewrites `file` with the report. A failed write is dropped: the report must never stop the engine.
    pub fn write(&self, file: &Path, at_ms: i64) {
        if let Ok(mut last) = LAST.lock() {
            *last = Some(self.clone());
        }
        LAST_AT_MS.store(at_ms, Ordering::Relaxed);
        let mut counted = self.clone();
        counted.acts += ACTS.load(Ordering::Relaxed);
        counted.programs_started += PROGRAMS.load(Ordering::Relaxed);
        let text = counted.render(at_ms, &Reading::take());
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(file)
        {
            let _ = f.write_all(text.as_bytes());
        }
    }
}

/// Writes the report only when the gate is open: at most once in `REFRESH_MS`, the last write being at `last_ms`.
/// A turn runs every second and the file is read once an hour, so the other writes are cost with no reader.
fn write_gated(report: &Report, file: &Path, at_ms: i64, last_ms: i64) -> bool {
    if !due(at_ms, last_ms) {
        return false;
    }
    report.write(file, at_ms);
    true
}

/// A turn's report, written at most once in `REFRESH_MS`. Gives true when it wrote.
pub fn write_if_due(report: &Report, file: &Path, at_ms: i64) -> bool {
    write_gated(report, file, at_ms, LAST_AT_MS.load(Ordering::Relaxed))
}

/// Whether a refresh at `at_ms` is due, the last report having been written at `last_ms`.
fn due(at_ms: i64, last_ms: i64) -> bool {
    at_ms - last_ms >= REFRESH_MS
}

/// Rewrites `file` with this process's memory and CPU now and the counts of the last turn's report, at most once in
/// `REFRESH_MS`. The walk calls it as it rests, so a walk that runs for hours does not leave the file, and the hourly
/// compare that reads it, at the figures of an earlier run. Gives true when it wrote.
pub fn refresh(file: &Path, at_ms: i64) -> bool {
    if !due(at_ms, LAST_AT_MS.load(Ordering::Relaxed)) {
        return false;
    }
    let report = LAST.lock().ok().and_then(|l| l.clone()).unwrap_or_default();
    report.write(file, at_ms);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(peak: u64) -> Reading {
        Reading {
            footprint: 1_500_000,
            peak,
            from_footprint: true,
            cpu_ms: 12.34,
        }
    }

    #[test]
    fn the_line_holds_every_field_the_ticket_names() {
        let report = Report {
            turns: 3,
            differs: 2,
            candidates: 9,
            asked: 4,
            ..Report::default()
        };
        let text = report.render(0, &reading(1_700_000));
        for key in [
            "\"footprintBytes\":1500000",
            "\"peakFootprintBytes\":1700000",
            "\"cpuMs\":12.3",
            "\"programsStarted\":0",
            "\"acts\":0",
            "\"differs\":2",
            "\"overBar\":false",
            "\"footprintSource\":\"footprint\"",
        ] {
            assert!(text.contains(key), "{key} missing in {text}");
        }
        assert_eq!(text.lines().count(), 1);
    }

    #[test]
    fn a_peak_over_five_megabytes_is_flagged() {
        let text = Report::default().render(0, &reading(MEMORY_BAR_BYTES + 1));
        assert!(text.contains("\"overBar\":true"), "{text}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_mac_footprint_is_read_and_the_peak_is_not_below_it() {
        let r = Reading::take();
        assert!(r.from_footprint);
        assert!(r.footprint > 100_000 && r.peak >= r.footprint, "{r:?}");
        assert!(r.footprint < 64 * 1024 * 1024, "{r:?}");
    }

    #[test]
    fn a_verdict_that_differs_from_a_node_keep_of_an_unchanged_folder_is_listed_with_both_reasons()
    {
        use crate::types::Verdict;
        let node = ("protected branch".to_string(), "p1".to_string());
        let mut r = Report::default();
        // The same keep, a changed folder and an unreadable one are no difference.
        assert!(!r.compare(
            "/w/a",
            &node,
            &Verdict::keep("protected branch"),
            Some("p1")
        ));
        assert!(!r.compare("/w/b", &node, &Verdict::Remove("idle".into()), Some("p2")));
        assert!(!r.compare("/w/c", &node, &Verdict::Remove("idle".into()), None));
        assert_eq!(r.differs, 0);
        assert!(r.compare("/w/d", &node, &Verdict::Remove("idle".into()), Some("p1")));
        assert!(r.compare("/w/e", &node, &Verdict::keep("open file"), Some("p1")));
        assert_eq!(r.differs, 2);
        let text = r.render(0, &reading(1_000_000));
        assert!(text.contains("\"differs\":2"), "{text}");
        assert!(text.contains("{\"item\":\"/w/d\",\"node\":{\"verdict\":\"keep\",\"reason\":\"protected branch\"},\"rust\":{\"verdict\":\"remove\",\"reason\":\"idle\"}}"), "{text}");
        assert!(text.contains("\"own\":{\"mb\":"), "{text}");
        assert!(
            text.contains("\"programs\":{\"mb\":0,\"cpuMs\":0,\"started\":0}"),
            "{text}"
        );
        assert_eq!(text.lines().count(), 1);
    }

    #[test]
    fn the_list_is_capped_and_the_count_is_not() {
        use crate::types::Verdict;
        let node = ("k".to_string(), "p".to_string());
        let mut r = Report::default();
        for i in 0..MAX_DIFFS + 5 {
            r.compare(
                &format!("/w/{i}"),
                &node,
                &Verdict::Remove("x".into()),
                Some("p"),
            );
        }
        assert_eq!(r.diffs.len(), MAX_DIFFS);
        assert_eq!(r.differs as usize, MAX_DIFFS + 5);
    }

    #[test]
    fn a_turn_report_is_written_once_per_gate() {
        let file = std::env::temp_dir().join(format!("sj-gated-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let r = Report::default();
        assert!(!write_gated(
            &r,
            &file,
            1_000_000 + REFRESH_MS - 1,
            1_000_000
        ));
        assert!(!file.exists(), "inside the gate nothing is written");
        assert!(write_gated(&r, &file, 1_000_000 + REFRESH_MS, 1_000_000));
        assert!(file.exists());
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn a_refresh_is_due_once_in_ten_seconds_and_writes_this_process_figures() {
        assert!(!due(1_000_000 + REFRESH_MS - 1, 1_000_000));
        assert!(due(1_000_000 + REFRESH_MS, 1_000_000));
        let file = std::env::temp_dir().join(format!("sj-refresh-{}.json", std::process::id()));
        Report::default().write(&file, 5);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("\"own\":{\"mb\":"), "{text}");
        std::fs::remove_file(&file).unwrap();
    }
}
