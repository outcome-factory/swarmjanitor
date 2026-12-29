//! The folder removal of the Rust loop. For each folder its judge lets go, `Cleaner::remove` calls the removal of
//! `act.rs` (which takes the lease, reads the setting again, checks the print and the mount, and asks the judge once
//! more), and keeps what `src/act.mjs` and `src/report.mjs` keep: one `act` log line for each folder, and the day's sums
//! by rule in `report.json` (`dayFrom` and `acts`, with the alert times left as they were).
//!
//! The loop reaches a `Cleaner` only through a `CleaningJudge`; no job of the engine builds one yet, so nothing cleans
//! with Rust until a later ticket wires it. Left to that part: the act line's `maker`, the free-disk correction of
//! cloned and hard-linked folders, the order of `relief`, and the day line at the end of a day.

use crate::act::{Acts, Check, Removal};
use crate::json::{self, Json};
use crate::log::Obj;
use crate::run::Judge;
use crate::types::Verdict;
use std::cell::RefCell;
use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The file of the day's sums, in the settings folder (`reportFile` of `src/report.mjs`).
pub const REPORT_FILE: &str = "report.json";

/// One rule's sum for the day: how many it cleared and the bytes that freed.
#[derive(Debug, Clone, PartialEq)]
pub struct Sum {
    pub count: i64,
    pub freed_bytes: i64,
}

/// What the check of a folder says, asked again at the moment of the removal.
pub type Recheck<'a> = &'a mut dyn FnMut() -> Result<Check, ()>;

pub struct Cleaner {
    acts: Acts,
    dir: PathBuf,
    day_from: i64,
    sums: Vec<(String, Sum)>,
    /// `alertedAt` and `memAlertedAt` as the file held them: the alerts are not this module's.
    alerts: [Json; 2],
}

/// The folder's size in bytes as `du` counts it: blocks of 512 bytes, links not followed, a file with several links once.
pub fn tree_bytes(path: &Path) -> Option<u64> {
    let mut seen: HashSet<(u64, u64)> = HashSet::new();
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let meta = dir.symlink_metadata().ok()?;
        total += meta.blocks() * 512;
        for entry in std::fs::read_dir(&dir).ok()? {
            let entry = entry.ok()?;
            let m = entry.path().symlink_metadata().ok()?;
            if m.is_dir() {
                stack.push(entry.path());
            } else if m.nlink() <= 1 || seen.insert((m.dev(), m.ino())) {
                total += m.blocks() * 512;
            }
        }
    }
    Some(total)
}

impl Cleaner {
    /// A cleaner over the settings folder `dir`; the day and its sums are read from `report.json` there.
    pub fn new(dir: &Path, now: i64) -> Cleaner {
        let saved = std::fs::read_to_string(dir.join(REPORT_FILE))
            .ok()
            .and_then(|t| json::parse(&t));
        let num = |k: &str| saved.as_ref().and_then(|s| s.get(k)).and_then(Json::as_int);
        // A saved time after now (the clock was set back) is not kept.
        let day_from = num("dayFrom").filter(|t| *t <= now).unwrap_or(now);
        let mut sums = Vec::new();
        if let Some(Json::Obj(by)) = saved.as_ref().and_then(|s| s.get("acts")) {
            for (rule, s) in by {
                let at = |k: &str| s.get(k).and_then(Json::as_int).unwrap_or(0).max(0);
                if at("count") > 0 {
                    sums.push((
                        rule.clone(),
                        Sum {
                            count: at("count"),
                            freed_bytes: at("freedBytes"),
                        },
                    ));
                }
            }
        }
        let alert = |k: &str| {
            saved
                .as_ref()
                .and_then(|s| s.get(k))
                .filter(|v| matches!(v, Json::Num(_)))
                .cloned()
                .unwrap_or(Json::Null)
        };
        Cleaner {
            acts: Acts::new(dir),
            dir: dir.to_path_buf(),
            day_from,
            sums,
            alerts: [alert("alertedAt"), alert("memAlertedAt")],
        }
    }

    pub fn with_acts(mut self, acts: Acts) -> Cleaner {
        self.acts = acts;
        self
    }

    /// The day's sums by rule, in the order the rules first cleared something.
    pub fn sums(&self) -> &[(String, Sum)] {
        &self.sums
    }

    /// Removes the folder at `path` judged as `judged` for `rule` (why: the judge's reason), when the removal of
    /// `act.rs` lets it go. `check` is the fresh check; `size` lists the folder's bytes when the check counted none.
    /// Gives the `act` line's object, or `None` when the lease or the setting refused (Node writes no line then).
    pub fn remove(
        &mut self,
        path: &str,
        judged: Option<&str>,
        rule: &str,
        why: &str,
        check: Recheck,
        size: &mut dyn FnMut(&Path) -> Option<u64>,
    ) -> Option<String> {
        let target = Path::new(path);
        let mut sized = || match check()? {
            Check::Go { bytes: None } => Ok(Check::Go {
                bytes: size(target),
            }),
            other => Ok(other),
        };
        let result = self.acts.remove(target, judged, &mut sized).ok()?;
        let head = Obj::new()
            .str("act", "remove")
            .str("subject", "folder")
            .str("target", path)
            .str("rule", rule)
            .str("why", why);
        let rec = match &result {
            Removal::Removed { bytes } => {
                let mut o = head.raw("done", "true");
                o = match bytes {
                    Some(b) => o.int("freedBytes", *b as i64),
                    None => o.raw("freedBytes", "null"),
                };
                self.count(rule, bytes.unwrap_or(0) as i64);
                o
            }
            Removal::Gone => head.raw("done", "false").raw("gone", "true"),
            Removal::Changed(m) => {
                let o = head.raw("done", "false").str("refused", m);
                if m.starts_with("it changed since") {
                    o.raw("changed", "true")
                } else {
                    o
                }
            }
            Removal::Kept(m) | Removal::Failed(m) => head.raw("done", "false").str("refused", m),
        };
        Some(Obj::new().raw("act", &rec.build()).build())
    }

    fn count(&mut self, rule: &str, bytes: i64) {
        match self.sums.iter_mut().find(|(r, _)| r == rule) {
            Some((_, s)) => {
                s.count += 1;
                s.freed_bytes += bytes;
            }
            None => self.sums.push((
                rule.to_string(),
                Sum {
                    count: 1,
                    freed_bytes: bytes,
                },
            )),
        }
        self.save();
    }

    /// The day's state as `report.json` holds it. A save that fails is dropped: the next act writes it again.
    fn save(&self) {
        let mut acts = Obj::new();
        for (rule, s) in &self.sums {
            let one = Obj::new()
                .int("count", s.count)
                .int("freedBytes", s.freed_bytes)
                .int("freedMb", 0)
                .build();
            acts = acts.raw(rule, &one);
        }
        let text = Obj::new()
            .int("dayFrom", self.day_from)
            .raw("acts", &acts.build())
            .raw("alertedAt", &self.alerts[0].render())
            .raw("memAlertedAt", &self.alerts[1].render())
            .build();
        let _ = crate::replace::replace(&self.dir.join(REPORT_FILE), |out| {
            use std::io::Write;
            out.write_all(text.as_bytes())?;
            out.write_all(b"\n")
        });
    }
}

/// A judge with a `Cleaner`: it answers as the judge inside does, and lets the loop remove the folders it let go.
pub struct CleaningJudge<J: Judge> {
    pub inner: J,
    pub cleaner: Cleaner,
    /// Lists a folder's bytes when the check counted none (a test gives its own).
    pub size: fn(&Path) -> Option<u64>,
}

impl<J: Judge> CleaningJudge<J> {
    pub fn new(inner: J, cleaner: Cleaner) -> Self {
        CleaningJudge {
            inner,
            cleaner,
            size: tree_bytes,
        }
    }
}

impl<J: Judge> Judge for CleaningJudge<J> {
    fn begin(&mut self) {
        self.inner.begin();
    }
    fn end(&mut self) {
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
        self.inner.ask_rule(path, rule)
    }
    fn print(&mut self, path: &str) -> Option<String> {
        self.inner.print(path)
    }
    fn note_events(&mut self, dirty: &crate::events::Dirty) {
        self.inner.note_events(dirty);
    }
    fn note_plain(&mut self, copies: Vec<(String, String)>) {
        self.inner.note_plain(copies);
    }
    fn act_remove(
        &mut self,
        path: &str,
        rule: Option<&str>,
        why: &str,
        judged: Option<&str>,
    ) -> Option<String> {
        // The fresh check asks the judge again: a keep now keeps the folder.
        let inner = RefCell::new(&mut self.inner);
        let mut check = || match inner.borrow_mut().ask_rule(path, rule).0 {
            Verdict::Remove(_) => Ok(Check::Go { bytes: None }),
            Verdict::Keep(w) | Verdict::Pause(w) => Ok(Check::Keep(w)),
        };
        self.cleaner.remove(
            path,
            judged,
            rule.unwrap_or("heat"),
            why,
            &mut check,
            &mut self.size,
        )
    }
}
