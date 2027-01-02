//! The verdict index: a walk asks the judge only about what can have changed since the last answer.
//!
//! `Indexed` wraps the loop's judge. It keeps one line for each folder the judge kept: which folder it was (device and
//! inode), the reason, who owned it and the time the question is due again. A walk that asks about a folder whose line
//! still holds gets the stored keep and nothing of the folder is read.
//!
//! Only keeps that a change to the files cannot lift are held (`hold_for`):
//! - a recent change: whatever is written, removed or renamed gets the present time, so the folder can only stay
//!   longer. The line is due when the change the judge found has grown old enough.
//! - the folder's own name.
//! - a checkout git could not be asked about. Whatever lifts it can only let the folder go, so holding it only delays a
//!   removal. The line is due when an event names something under the folder, when events under it were lost, when the
//!   folder or its git folder's `HEAD`, `index` or `refs` changed (the test for places no event covers, the temporary
//!   folders), and by its age.
//!
//! Every other keep (a process, an open file, a session, a lock, git, a failed read, a reason not named here) is
//! asked on every walk, as before. A removal is never stored: it is always judged by a full fresh look.
//!
//! All lines are due at once when the judge's context changes (`Facts::context`: the rules, the settings, the
//! protected list, the restart, the low space mark, the engine). A line is due when the folder is another one, when the
//! owner readers answer differently, and at the latest after `MAX_HOLD_MS`. Once a week a walk asks everything and logs
//! where the index would have answered otherwise.

use crate::cache::aging_until;
use crate::linetable::{Line, Table};
use crate::run::{Go, Judge};
use crate::types::Verdict;
use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

/// The file of the settings folder that holds the lines.
pub const INDEX_FILE: &str = "walk-index.list";
/// The longest a keep is held. Each line is due between half of it and all of it, so they do not fall due together.
pub const MAX_HOLD_MS: i64 = 24 * 60 * 60 * 1000;
/// How often a walk asks everything and compares.
pub const FULL_EVERY_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// Every keep that says a checkout could not be checked begins with this.
const UNCHECKED: &str = "a git checkout that could not be checked";
/// Past this many folders named by events between two walks, every such line is due.
const MAX_TOUCHED: usize = 100_000;

/// Keeps for a change that was recent. The judge notes how recent (`due.rs`); with no note the folder is asked again.
const TIME_KEEPS: &[&str] = &[
    crate::judge::BACKSTOP_KEEP,
    "changed too recently",
    "something in it changed since the last restart and within the idle days, or that could not be checked",
    "its checkout changed since the last restart or within the idle days",
    "no session owns it, and it changed since the last restart and within the idle days, or that could not be checked",
    "it changed since the last restart or within the idle days, or that could not be checked",
    "something in it or in its git folder changed within the quiet hours, or that could not be checked",
];

/// The keeps of a plain copy that git's answer gave. Whatever lifts one can only let the copy go, so holding it only
/// delays a removal; it is held like an unchecked checkout.
const PLAIN_KEEPS: &[&str] = &[
    crate::plaincopy::UNMATCHED_COPY,
    "the commit it matches is on no remote that still exists, or git could not say",
];

/// How long from now the keep `why` holds with no look at the folder; `None` when it is asked on every walk.
/// `gap` is what the walks of the question noted.
pub fn hold_for(why: &str, gap: Option<i64>) -> Option<i64> {
    if TIME_KEEPS.contains(&why) {
        return gap;
    }
    (why == "an app's own name"
        || why.starts_with("no rule reaches ")
        || why.starts_with(UNCHECKED)
        || PLAIN_KEEPS.contains(&why))
    .then_some(MAX_HOLD_MS)
}

/// The folder and its git folder's `HEAD`, `index` and `refs` as one number: which files they are and their times.
fn stamp(path: &str) -> u64 {
    let dot = format!("{path}/.git");
    // A linked worktree's `.git` is a file that names its git folder.
    let git = std::fs::read_to_string(&dot)
        .ok()
        .and_then(|t| t.strip_prefix("gitdir:").map(|d| d.trim().to_string()))
        .map_or_else(
            || dot.clone(),
            |d| {
                if d.starts_with('/') {
                    d
                } else {
                    format!("{path}/{d}")
                }
            },
        );
    let mut seen = String::new();
    for part in [
        path.to_string(),
        dot,
        format!("{git}/HEAD"),
        format!("{git}/index"),
        format!("{git}/refs"),
    ] {
        if let Ok(m) = std::fs::symlink_metadata(part) {
            seen.push_str(&format!(
                "{}.{}.{}.{}.{}",
                m.ino(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec()
            ));
        }
        seen.push(';');
    }
    crate::owners::fnv1a(&seen)
}

/// Whether the temporary folders hold `path`: they lose events all the time, so a lost event says nothing there.
fn temporary(path: &str) -> bool {
    [
        "/private/tmp/",
        "/tmp/",
        "/private/var/folders/",
        "/var/folders/",
    ]
    .iter()
    .any(|t| path.starts_with(t))
}

/// Whether one of `path` and `other` is or holds the other.
fn overlaps(path: &str, other: &str) -> bool {
    let within = |a: &str, b: &str| {
        a.strip_prefix(b.trim_end_matches('/'))
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    within(path, other) || within(other, path)
}

/// A judge the index can stand before.
pub trait Facts: Judge {
    /// The time the judge's look is taken at.
    fn now_ms(&self) -> i64;
    /// What every answer depends on beside the folder. Another value makes every line due.
    fn context(&mut self) -> u64;
    /// What the owner readers say of the folder, as a small number. Asked for a held line, so it must be cheap.
    fn owner_mark(&mut self, path: &str, rule: Option<&str>) -> u8;
}

/// What one walk did with the index.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    /// Keeps answered by a line.
    pub held: u64,
    /// Folders put to the judge.
    pub asked: u64,
    /// In a full walk: lines not yet due that the judge answered otherwise.
    pub differed: u64,
}

pub struct Indexed<J: Facts> {
    inner: J,
    file: PathBuf,
    open: Option<Table>,
    /// This walk asks everything.
    full: bool,
    pub counts: Counts,
    note: Option<String>,
    /// Since the last walk: each folder an event named and every folder above it, as hashes; the places events were
    /// lost under; and whether too many were named to keep.
    touched: HashSet<u64>,
    lost: Vec<String>,
    all_touched: bool,
    /// Since a start: what changed while the engine was off is due, whatever its line, until the walk ends.
    replayed: bool,
}

fn key(path: &str, rule: Option<&str>) -> u64 {
    crate::owners::fnv1a(&format!("{path}\t{}", rule.unwrap_or("")))
}

impl<J: Facts> Indexed<J> {
    pub fn new(inner: J, file: PathBuf) -> Indexed<J> {
        Indexed {
            inner,
            file,
            open: None,
            full: false,
            counts: Counts::default(),
            note: None,
            touched: HashSet::new(),
            lost: Vec::new(),
            all_touched: false,
            replayed: false,
        }
    }

    fn open(&mut self) {
        if self.open.is_some() {
            return;
        }
        let context = self.inner.context();
        let now = self.inner.now_ms();
        let mut held = Table::open(&self.file, context, now);
        self.full = now.saturating_sub(held.full_at) >= FULL_EVERY_MS;
        if self.full {
            held.full_at = now;
        }
        self.counts = Counts::default();
        self.open = Some(held);
    }

    fn note(&mut self, dirty: &crate::events::Dirty) {
        self.replayed |= dirty.replayed;
        for folder in &dirty.folders {
            let mut at = folder.as_str();
            while !at.is_empty() && !self.all_touched {
                if !self.touched.insert(crate::owners::fnv1a(at)) {
                    break;
                }
                self.all_touched = self.touched.len() > MAX_TOUCHED;
                at = at.rsplit_once('/').map_or("", |p| p.0);
            }
        }
        for place in &dirty.lost {
            if !self.lost.contains(place) && self.lost.len() < 256 {
                self.lost.push(place.clone());
            }
        }
    }

    /// Whether something was named or lost under the folder. The temporary folders lose events all the time, so a loss
    /// says nothing there; a history that could not be read after a start does.
    fn named(&self, path: &str) -> bool {
        self.all_touched
            || self.touched.contains(&crate::owners::fnv1a(path))
            || ((self.replayed || !temporary(path)) && self.lost.iter().any(|l| overlaps(path, l)))
    }

    /// Whether a line with a stamp still holds: nothing named or lost under the folder, and the same stamp.
    fn unchanged(&self, path: &str, held: u64) -> bool {
        !self.named(path) && stamp(path) == held
    }

    fn answer(&mut self, path: &str, rule: Option<&str>) -> (Verdict, u8) {
        self.open();
        let now = self.inner.now_ms();
        let k = key(path, rule);
        let found = std::fs::symlink_metadata(path)
            .ok()
            .map(|m| (m.dev(), m.ino()));
        let line = self.open.as_ref().and_then(|h| h.get(k));
        let holds = match (line, found) {
            // A due time further off than a keep is ever held for is not one this code wrote.
            (Some(l), Some((dev, ino))) => {
                (l.dev, l.ino) == (dev, ino)
                    && l.due > now
                    && l.due - now <= MAX_HOLD_MS
                    && l.owner == self.inner.owner_mark(path, rule)
                    && (l.stamp == 0 || self.unchanged(path, l.stamp))
                    && !(self.replayed && self.named(path))
            }
            _ => false,
        };
        if holds && !self.full {
            if let (Some(h), Some(l)) = (self.open.as_mut(), line) {
                if let Some(why) = h.reason(l.reason).cloned() {
                    h.touch(k);
                    self.counts.held += 1;
                    let v = if l.pause {
                        Verdict::Pause(why)
                    } else {
                        Verdict::Keep(why)
                    };
                    return (v, l.question);
                }
            }
        }
        self.counts.asked += 1;
        // Read before the question, so a change during it makes the line due.
        let before = stamp(path);
        crate::due::take();
        let answer = self.inner.ask_rule(path, rule);
        let gap = crate::due::take();
        if holds && self.full {
            let same = self.open.as_ref().zip(line).is_some_and(|(h, l)| {
                matches!(&answer.0, Verdict::Keep(w) | Verdict::Pause(w)
                    if h.reason(l.reason) == Some(w))
            });
            self.counts.differed += u64::from(!same);
        }
        let owner = self.inner.owner_mark(path, rule);
        if let Some(h) = self.open.as_mut() {
            let (why, pause) = match &answer.0 {
                Verdict::Keep(w) => (Some(w.as_str()), false),
                Verdict::Pause(w) => (Some(w.as_str()), true),
                Verdict::Remove(_) => (None, false),
            };
            let new = why.zip(found).and_then(|(why, (dev, ino))| {
                let hold = hold_for(why, gap)?;
                let due = (now.saturating_add(hold)).min(aging_until(path, now, MAX_HOLD_MS));
                Some(Line {
                    dev,
                    ino,
                    due,
                    reason: h.reason_of(why)?,
                    owner,
                    question: answer.1,
                    pause,
                    stamp: if why.starts_with(UNCHECKED) || PLAIN_KEEPS.contains(&why) {
                        before
                    } else {
                        0
                    },
                })
            });
            match new {
                Some(l) => h.insert(k, l, now),
                None => h.remove(k),
            }
        }
        answer
    }

    fn close(&mut self) {
        let Some(held) = self.open.take() else { return };
        self.touched.clear();
        self.lost.clear();
        self.all_touched = false;
        self.replayed = false;
        held.commit();
        let c = self.counts;
        self.note = Some(format!(
            "{{\"at\":\"{}\",\"engine\":\"rust\",\"event\":\"index\",\"held\":{},\"asked\":{},\"full\":{},\"differed\":{}}}",
            crate::log::iso(crate::log::now_ms()),
            c.held,
            c.asked,
            self.full,
            c.differed
        ));
    }
}

impl<J: Facts> Judge for Indexed<J> {
    fn begin(&mut self) {
        self.inner.begin();
    }
    fn end(&mut self) {
        self.close();
        self.inner.end();
    }
    fn ask(&mut self, path: &str) -> Verdict {
        self.inner.ask(path)
    }
    fn ask_asked(&mut self, path: &str) -> (Verdict, u8) {
        self.inner.ask_asked(path)
    }
    fn look_print(&mut self) -> Option<String> {
        self.inner.look_print()
    }
    fn ask_rule(&mut self, path: &str, rule: Option<&str>) -> (Verdict, u8) {
        self.answer(path, rule)
    }
    /// The look before a removal is the judge's own, never a line.
    fn recheck_rule(&mut self, path: &str, rule: Option<&str>) -> (Verdict, u8) {
        self.inner.recheck_rule(path, rule)
    }
    fn print(&mut self, path: &str) -> Option<String> {
        self.inner.print(path)
    }
    fn note_events(&mut self, dirty: &crate::events::Dirty) {
        self.note(dirty);
        self.inner.note_events(dirty);
    }
    fn note_plain(&mut self, plain: std::rc::Rc<crate::plainset::PlainSet>) {
        self.inner.note_plain(plain);
    }
    fn owner_of(&mut self, path: &str) -> Option<(String, String)> {
        self.inner.owner_of(path)
    }
    fn note_unmatched(&mut self, folders: Vec<String>) {
        self.inner.note_unmatched(folders);
    }
    fn low_space(&self) -> bool {
        self.inner.low_space()
    }
    fn act_removes(&mut self, goes: Vec<Go>, now: i64) -> Vec<String> {
        self.inner.act_removes(goes, now)
    }
    fn act_removes_checked(
        &mut self,
        goes: Vec<Go>,
        now: i64,
        may: &mut crate::run::MayRemove,
        emit: &mut dyn FnMut(String),
    ) {
        self.inner.act_removes_checked(goes, now, may, emit)
    }
    fn find_extra(&mut self) -> Vec<(String, &'static str)> {
        self.inner.find_extra()
    }
    /// The day line of the judge, or the line of this walk's index.
    fn day_line(&mut self, now: i64) -> Option<String> {
        self.inner.day_line(now).or_else(|| self.note.take())
    }
    fn act_remove(
        &mut self,
        path: &str,
        rule: Option<&str>,
        why: &str,
        judged: Option<&str>,
    ) -> Option<String> {
        self.inner.act_remove(path, rule, why, judged)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_lost_event_reaches_what_is_under_it_and_what_holds_it_outside_the_temporary_folders() {
        use super::{overlaps, temporary};
        assert!(overlaps("/h/code/a", "/h/code") && overlaps("/h/code", "/h/code/a"));
        assert!(!overlaps("/h/code2", "/h/code"));
        assert!(temporary("/private/tmp/x") && !temporary("/h/tmp/x"));
    }
}
