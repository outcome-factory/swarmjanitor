//! The three notices that say the engine has stopped cleaning (`rust-alarms.json` in the settings folder keeps their
//! state across restarts, written through `replace`):
//!
//! - no walk has ended for 3 planned intervals (`WALK_EVERY_S` each);
//! - the disk has stayed under its low-space mark and the walks end but remove nothing for 6 hours: the notice names
//!   the largest reasons for keeping;
//! - the engine was started 3 times in an hour (it was restarted after a crash).
//!
//! Each notice comes once; it can come again only after its fault has ended. This file only decides; `notify.rs`
//! shows a notice, and it shows none in a test run.

use crate::consts::WALK_EVERY_S;
use crate::json::{parse, Json};
use crate::log::Obj;
use std::path::Path;

pub const FILE: &str = "rust-alarms.json";
const HOUR_MS: i64 = 3_600_000;
/// No walk has ended for this long: 3 planned intervals.
pub const NO_WALK_MS: i64 = 3 * WALK_EVERY_S as i64 * 1000;
/// The disk is low and walks remove nothing for this long.
pub const NO_REMOVAL_MS: i64 = 6 * HOUR_MS;
/// Starts in one hour that make a crash loop.
pub const CRASH_STARTS: usize = 3;
/// The reasons the second notice names.
const NAMED_REASONS: usize = 3;
/// The start times kept.
const KEEP_STARTS: usize = 10;

/// One notice to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
}

/// What the engine remembers between turns and starts.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct State {
    /// When the engine first saw this state (the base of the first notice before any walk ended).
    pub since: i64,
    /// When the last walk ended; 0 when none has.
    pub walk_end: i64,
    /// When the last walk that removed something ended; 0 when none has.
    pub removed_at: i64,
    /// Since when the disk has been seen under its mark; 0 when it is not.
    pub low_since: i64,
    pub starts: Vec<i64>,
    /// The largest reasons for keeping in the last walk.
    pub reasons: String,
    /// Which notices have been shown and whose fault has not ended: no walk, no removal, crash loop.
    pub fired: [bool; 3],
}

/// The first `NAMED_REASONS` entries of a `keptByReason` text (it is sorted, most first).
fn top_reasons(text: &str) -> String {
    text.split("; ")
        .filter(|s| !s.is_empty())
        .take(NAMED_REASONS)
        .collect::<Vec<_>>()
        .join("; ")
}

impl State {
    pub fn from_text(text: &str) -> State {
        let Some(j) = parse(text) else {
            return State::default();
        };
        let n = |k: &str| j.get(k).and_then(Json::as_int).unwrap_or(0);
        let fired = j.get("fired").map(Json::arr).unwrap_or_default();
        let flag = |i: usize| fired.get(i).and_then(Json::as_bool).unwrap_or(false);
        State {
            since: n("since"),
            walk_end: n("walkEnd"),
            removed_at: n("removedAt"),
            low_since: n("lowSince"),
            starts: j
                .get("starts")
                .map(Json::arr)
                .unwrap_or_default()
                .iter()
                .filter_map(Json::as_int)
                .collect(),
            reasons: j
                .get("reasons")
                .and_then(Json::as_str)
                .unwrap_or_default()
                .to_string(),
            fired: [flag(0), flag(1), flag(2)],
        }
    }

    pub fn render(&self) -> String {
        let starts: Vec<String> = self.starts.iter().map(i64::to_string).collect();
        let fired: Vec<&str> = self
            .fired
            .iter()
            .map(|f| if *f { "true" } else { "false" })
            .collect();
        Obj::new()
            .int("since", self.since)
            .int("walkEnd", self.walk_end)
            .int("removedAt", self.removed_at)
            .int("lowSince", self.low_since)
            .raw("starts", &format!("[{}]", starts.join(",")))
            .str("reasons", &self.reasons)
            .raw("fired", &format!("[{}]", fired.join(",")))
            .build()
    }

    /// The engine started at `now`.
    pub fn note_start(&mut self, now: i64) {
        if self.since == 0 {
            self.since = now;
        }
        self.starts.push(now);
        let extra = self.starts.len().saturating_sub(KEEP_STARTS);
        self.starts.drain(..extra);
    }

    /// A walk ended at `now`; it removed `removed` items and kept the rest for `reasons` (`keptByReason`).
    pub fn note_walk(&mut self, now: i64, removed: i64, reasons: &str) {
        self.walk_end = now;
        if removed > 0 {
            self.removed_at = now;
        }
        self.reasons = top_reasons(reasons);
    }

    /// The notices due at `now`; `low` says the disk is under its mark. A notice already shown for a fault that has
    /// not ended is not given again.
    pub fn check(&mut self, now: i64, low: bool) -> Vec<Notice> {
        if self.since == 0 {
            self.since = now;
        }
        self.low_since = match (low, self.low_since) {
            (false, _) => 0,
            (true, 0) => now,
            (true, s) => s,
        };
        let stalled = now - self.walk_end.max(self.since) >= NO_WALK_MS;
        let walking = self.walk_end > 0 && now - self.walk_end < NO_WALK_MS;
        let idle = low && walking && now - self.low_since.max(self.removed_at) >= NO_REMOVAL_MS;
        let looping = self.starts.iter().filter(|s| now - **s < HOUR_MS).count() >= CRASH_STARTS;
        let mut out = Vec::new();
        for (i, fault) in [stalled, idle, looping].into_iter().enumerate() {
            if !fault {
                self.fired[i] = false;
            } else if !self.fired[i] {
                self.fired[i] = true;
                out.push(self.notice(i));
            }
        }
        out
    }

    fn notice(&self, which: usize) -> Notice {
        let (title, body) = match which {
            0 => (
                "Swarm Janitor has stopped cleaning",
                format!("No walk has ended for {} minutes.", NO_WALK_MS / 60_000),
            ),
            1 => (
                "Swarm Janitor removes nothing while the disk is low",
                if self.reasons.is_empty() {
                    format!(
                        "Walks end, but nothing was removed for {} hours.",
                        NO_REMOVAL_MS / HOUR_MS
                    )
                } else {
                    format!(
                        "Walks end, but nothing was removed for {} hours. Largest reasons for keeping: {}.",
                        NO_REMOVAL_MS / HOUR_MS,
                        self.reasons
                    )
                },
            ),
            _ => (
                "Swarm Janitor keeps restarting",
                format!(
                    "The engine started {CRASH_STARTS} times in the last hour: it is crashing."
                ),
            ),
        };
        Notice {
            title: title.to_string(),
            body,
        }
    }
}

/// The state and its file, for the loop.
pub struct Alarms {
    file: std::path::PathBuf,
    state: State,
    /// The last turn a check ran, so a turn each second does not read the disk each second.
    checked_at: i64,
}

/// How often the turn's check runs.
const CHECK_EVERY_MS: i64 = 60_000;

impl Alarms {
    /// Opens the state of the settings folder `dir` and records a start at `now`.
    pub fn open(dir: &Path, now: i64) -> Alarms {
        let file = dir.join(FILE);
        let mut state = std::fs::read_to_string(&file)
            .map(|t| State::from_text(&t))
            .unwrap_or_default();
        state.note_start(now);
        Alarms {
            file,
            state,
            checked_at: 0,
        }
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    fn save(&self) {
        let text = self.state.render();
        let _ = crate::replace::replace(&self.file, |w| {
            use std::io::Write;
            w.write_all(text.as_bytes())
        });
    }

    /// Records a walk and gives the notices due.
    pub fn walk_ended(&mut self, now: i64, removed: i64, reasons: &str, low: bool) -> Vec<Notice> {
        self.state.note_walk(now, removed, reasons);
        self.checked_at = now;
        let out = self.state.check(now, low);
        self.save();
        out
    }

    /// A turn: checks at most once a minute (`low` is read only then) and gives the notices due.
    pub fn turn(&mut self, now: i64, low: &dyn Fn() -> bool) -> Vec<Notice> {
        if self.checked_at != 0 && now - self.checked_at < CHECK_EVERY_MS {
            return Vec::new();
        }
        self.checked_at = now;
        let out = self.state.check(now, low());
        // Once a minute, so the start and the low-disk time survive a crash.
        self.save();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;

    #[test]
    fn no_walk_for_three_intervals_gives_one_notice_until_a_walk_ends() {
        let mut s = State::default();
        s.note_start(MIN);
        assert!(s.check(NO_WALK_MS + MIN - 1, false).is_empty());
        let first = s.check(NO_WALK_MS + MIN, false);
        assert_eq!(first.len(), 1);
        assert!(first[0].title.contains("stopped cleaning"));
        assert!(s.check(NO_WALK_MS + 10 * MIN, false).is_empty());
        s.note_walk(NO_WALK_MS + 11 * MIN, 1, "");
        assert!(s.check(NO_WALK_MS + 12 * MIN, false).is_empty());
        // The fault came back: one more notice.
        let again = s.check(NO_WALK_MS + 11 * MIN + NO_WALK_MS, false);
        assert_eq!(again.len(), 1);
    }

    #[test]
    fn a_walk_that_ended_lately_means_no_notice() {
        let mut s = State::default();
        s.note_start(MIN);
        s.note_walk(100 * MIN, 0, "");
        assert!(s.check(100 * MIN + NO_WALK_MS - 1, false).is_empty());
    }

    #[test]
    fn a_low_disk_with_no_removal_for_six_hours_names_the_largest_reasons() {
        let mut s = State::default();
        s.note_start(MIN);
        let reasons =
            "in use [worktrees]=40; recent [session-scratch]=9; owner alive [worktrees]=3; other=1";
        let mut now = 0;
        let mut got = Vec::new();
        while now <= NO_REMOVAL_MS + HOUR_MS {
            now += 15 * MIN;
            s.note_walk(now, 0, reasons);
            got.extend(s.check(now, true));
        }
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].body.contains("in use [worktrees]=40"));
        assert!(got[0].body.contains("owner alive [worktrees]=3"));
        assert!(!got[0].body.contains("other=1"));
        // It is not given again while the fault stands, and a removal ends the fault.
        s.note_walk(now + 15 * MIN, 2, reasons);
        assert!(s.check(now + 15 * MIN, true).is_empty());
        assert!(!s.fired[1]);
    }

    #[test]
    fn no_notice_when_the_disk_has_room_or_something_was_removed() {
        let mut s = State::default();
        s.note_start(MIN);
        let mut now = 0;
        while now <= 2 * NO_REMOVAL_MS {
            now += 15 * MIN;
            s.note_walk(now, 0, "x=1");
            assert!(s.check(now, false).is_empty());
        }
        let mut s = State::default();
        s.note_start(MIN);
        now = 0;
        while now <= 2 * NO_REMOVAL_MS {
            now += 15 * MIN;
            s.note_walk(now, 1, "x=1");
            assert!(s.check(now, true).is_empty());
        }
    }

    #[test]
    fn three_starts_in_an_hour_give_one_notice() {
        let mut s = State::default();
        s.note_start(MIN);
        s.note_walk(0, 0, "");
        s.note_start(7 * MIN);
        assert!(s.check(7 * MIN, false).is_empty());
        s.note_start(14 * MIN);
        let got = s.check(14 * MIN, false);
        assert_eq!(got.len(), 1);
        assert!(got[0].title.contains("restarting"));
        s.note_start(21 * MIN);
        assert!(s.check(21 * MIN, false).is_empty());
        // An hour on, the starts are old: the fault ended and may come again.
        s.note_walk(100 * MIN, 0, "");
        assert!(s.check(100 * MIN, false).is_empty());
        assert!(!s.fired[2]);
    }

    #[test]
    fn the_state_survives_a_restart_through_its_file() {
        let dir = std::env::temp_dir().join(format!("sj-alarms-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut now = 1_000_000;
        let mut shown = 0;
        // A crash loop: the engine starts every 7 minutes and never ends a walk.
        for _ in 0..8 {
            let mut a = Alarms::open(&dir, now);
            shown += a.turn(now, &|| false).len();
            now += 7 * MIN;
        }
        // Started 8 times with no walk: the crash notice once, the no-walk notice once.
        assert_eq!(shown, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_state_text_reads_back() {
        let mut s = State::default();
        s.note_start(5);
        s.note_walk(9, 1, "a=2; b=1");
        s.fired = [true, false, true];
        assert_eq!(State::from_text(&s.render()), s);
        assert_eq!(State::from_text("not json"), State::default());
    }
}
