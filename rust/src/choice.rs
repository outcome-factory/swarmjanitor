//! The saved facts of the Node engine's choices, judged again by the Rust engine. Node saves one line for each item it judged
//! (`choice-facts.jsonl`, `src/choices.mjs`); this part reads the lines it has not judged, gives its own verdict from the
//! facts alone and appends it to `choice-rust.jsonl`. It reads no disk, starts no program, ends nothing and removes
//! nothing: the verdict is only written down, and the Node engine's hourly compare puts the two side by side.
//!
//! A fact line: `{"id","kind":"folder"|"program","name","read","owner":"mine"|"over"|"none"|"unknown","stop"}`.
//! `stop` is the number of the judge question that kept the item in Node (0: none did). The cheap questions (the owner
//! can be read, the owner is alive, an app's own name, a system process) are answered here from their own facts. The
//! costly ones (changed lately 7, in use 3, unsaved work 4, protected 5, safe to touch 6) cost Node a disk read, a git
//! run or a process list, so their answer is the fact; this part never reads them again.
//! No transcript text and no full path is kept: `name` is the last part of a folder path or the program's file name.
//! The output file is rolled at `ROLL_BYTES` (the old one is replaced), so both files together stay under `2 * ROLL_BYTES`.

use crate::json::{self, Json};
use crate::types::Verdict;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

pub const FACTS: &str = "choice-facts.jsonl";
pub const FACTS_OLD: &str = "choice-facts.old.jsonl";
pub const OUT: &str = "choice-rust.jsonl";
pub const OUT_OLD: &str = "choice-rust.old.jsonl";
/// The output file is rolled at this size.
pub const ROLL_BYTES: u64 = 2 * 1024 * 1024;
/// Facts judged in one pass, at most, so a pass stays short.
pub const PER_PASS: usize = 2000;

/// One saved fact, as far as this part reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    pub id: String,
    pub program: bool,
    pub name: String,
    pub read: bool,
    pub owner: String,
    pub stop: u8,
}

pub fn parse(line: &str) -> Option<Fact> {
    let v = json::parse(line)?;
    let kind = v.get("kind")?.as_str()?;
    if kind != "folder" && kind != "program" {
        return None;
    }
    Some(Fact {
        id: v.get("id")?.as_str()?.to_string(),
        program: kind == "program",
        name: v
            .get("name")
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_string(),
        read: v.get("read").and_then(Json::as_bool).unwrap_or(false),
        owner: v
            .get("owner")
            .and_then(Json::as_str)
            .unwrap_or("unknown")
            .to_string(),
        stop: v.get("stop").and_then(Json::as_f64).unwrap_or(0.0) as u8,
    })
}

fn is_app_name(name: &str) -> bool {
    let n = name.to_lowercase();
    n == "homed"
        || n == "temporaryitems"
        || [
            ".", "com.", "org.", "net.", "io.", "notion.", "group.", "claude",
        ]
        .iter()
        .any(|s| n.starts_with(s))
}

/// The verdict on the facts alone, in the order of the Node judge. Only a fact that proves every question passed
/// gives a removal; anything missing keeps.
pub fn judge_fact(f: &Fact) -> Verdict {
    if !f.read {
        return Verdict::keep("its owner cannot be read");
    }
    if f.owner == "mine" {
        return Verdict::keep("its owner is alive");
    }
    if !f.program && is_app_name(&f.name) {
        return Verdict::keep("an app's own name");
    }
    if f.program && (f.name.is_empty() || f.name == "launchd") {
        return Verdict::keep("a system process");
    }
    if f.stop != 0 {
        return Verdict::keep(&format!("question {} of the judge keeps it", f.stop));
    }
    let why = if f.owner == "over" {
        "its owner is gone"
    } else {
        "no owner is known and it is idle past the backstop"
    };
    Verdict::Remove(why.to_string())
}

fn class(v: &Verdict) -> &'static str {
    match v {
        Verdict::Keep(_) => "keep",
        Verdict::Remove(_) => "remove",
        Verdict::Pause(_) => "pause",
    }
}

fn out_line(id: &str, v: &Verdict) -> String {
    let why = match v {
        Verdict::Keep(w) | Verdict::Remove(w) | Verdict::Pause(w) => w,
    };
    let mut s = String::from("{\"id\":");
    crate::log::json_string(id, &mut s);
    s.push_str(",\"verdict\":\"");
    s.push_str(class(v));
    s.push_str("\",\"why\":");
    crate::log::json_string(why, &mut s);
    s.push_str("}\n");
    s
}

/// The id of the last line of the output file (the last item judged), read from its end.
fn last_id(path: &Path) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let from = len.saturating_sub(1024);
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut tail = String::new();
    f.read_to_string(&mut tail).ok()?;
    let line = tail
        .lines()
        .rev()
        .find(|l| l.starts_with('{') && l.ends_with('}'))?;
    json::parse(line)?.get("id")?.as_str().map(str::to_string)
}

/// The pass's own clock, by wall time and not by turn count: due at the first call, then every `CHOICE_EVERY_S`.
#[derive(Debug, Default)]
pub struct Clock {
    next_ms: Option<i64>,
}

impl Clock {
    pub fn due(&mut self, now_ms: i64) -> bool {
        if self.next_ms.is_some_and(|n| now_ms < n) {
            return false;
        }
        self.next_ms = Some(now_ms + crate::consts::CHOICE_EVERY_S as i64 * 1000);
        true
    }
}

/// Wall time one pass may spend, so a start with a big backlog catches up over a few passes and never holds a walk.
pub const PASS_MS: u128 = 1500;

fn append(dir: &Path, lines: &str) {
    let out = dir.join(OUT);
    if fs::metadata(&out).is_ok_and(|m| m.len() >= ROLL_BYTES) {
        crate::replace::roll(&out, &dir.join(OUT_OLD));
    }
    if let Ok(mut f) = OpenOptions::new().append(true).create(true).open(&out) {
        let _ = f.write_all(lines.as_bytes());
    }
}

/// Judges the facts in `dir` that have no verdict yet and appends each verdict to `choice-rust.jsonl`. Gives how many.
pub fn pass(dir: &Path) -> usize {
    pass_within(dir, PASS_MS)
}

/// As `pass`, drains the backlog: the facts are read once and the verdicts are written `PER_PASS` at a time, so one
/// write holds at most `PER_PASS` lines, until no unjudged fact is left or `budget_ms` of wall time is spent (the rest
/// waits for the next call, which goes on from the last verdict written).
pub fn pass_within(dir: &Path, budget_ms: u128) -> usize {
    let out = dir.join(OUT);
    let last = last_id(&out).or_else(|| last_id(&dir.join(OUT_OLD)));
    let started = std::time::Instant::now();
    let mut lines = String::new();
    let (mut n, mut batch) = (0, 0);
    'files: for name in [FACTS_OLD, FACTS] {
        let Ok(file) = File::open(dir.join(name)) else {
            continue;
        };
        for line in BufReader::new(file).lines() {
            let Ok(line) = line else { continue 'files };
            let Some(f) = parse(&line) else { continue };
            if last.as_deref().is_some_and(|l| f.id.as_str() <= l) {
                continue;
            }
            lines.push_str(&out_line(&f.id, &judge_fact(&f)));
            n += 1;
            batch += 1;
            if batch >= PER_PASS {
                append(dir, &lines);
                lines.clear();
                batch = 0;
                if started.elapsed().as_millis() >= budget_ms {
                    break 'files;
                }
            }
        }
    }
    if batch > 0 {
        append(dir, &lines);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact(program: bool, name: &str, read: bool, owner: &str, stop: u8) -> Fact {
        Fact {
            id: "1".into(),
            program,
            name: name.into(),
            read,
            owner: owner.into(),
            stop,
        }
    }

    #[test]
    fn the_clock_is_due_at_once_and_then_by_wall_time() {
        let mut c = Clock::default();
        let step = crate::consts::CHOICE_EVERY_S as i64 * 1000;
        assert!(c.due(5_000));
        assert!(!c.due(5_000 + step - 1));
        assert!(c.due(5_000 + step));
        // Turn counts do not matter: a late check after a long turn is due once, not many times.
        assert!(c.due(5_000 + step * 10));
        assert!(!c.due(5_000 + step * 10 + 1));
    }

    #[test]
    fn a_folder_whose_owner_is_gone_and_no_question_kept_is_removed() {
        let v = judge_fact(&fact(false, "build-1", true, "over", 0));
        assert!(matches!(v, Verdict::Remove(_)), "{v:?}");
    }

    #[test]
    fn a_folder_node_kept_for_a_question_stays_kept() {
        let v = judge_fact(&fact(false, "build-1", true, "unknown", 4));
        assert!(v.is_keep(), "{v:?}");
    }

    #[test]
    fn a_program_whose_owner_is_gone_is_stopped_and_one_with_a_live_owner_is_kept() {
        assert!(matches!(
            judge_fact(&fact(true, "node", true, "over", 0)),
            Verdict::Remove(_)
        ));
        assert!(judge_fact(&fact(true, "node", true, "mine", 0)).is_keep());
    }

    #[test]
    fn what_cannot_be_read_or_is_an_app_name_or_a_system_process_is_kept_even_when_node_cleared_it()
    {
        assert!(judge_fact(&fact(false, "x", false, "over", 0)).is_keep());
        assert!(judge_fact(&fact(false, "com.apple.thing", true, "over", 0)).is_keep());
        assert!(judge_fact(&fact(true, "launchd", true, "over", 0)).is_keep());
    }

    #[test]
    fn a_pass_judges_each_new_line_once_and_a_bad_line_is_skipped() {
        let dir = std::env::temp_dir().join(format!("sj-choice-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let l = |id: &str, owner: &str| {
            format!("{{\"id\":\"{id}\",\"kind\":\"folder\",\"name\":\"a\",\"read\":true,\"owner\":\"{owner}\",\"stop\":0}}\n")
        };
        fs::write(
            dir.join(FACTS),
            format!("{}not json\n{}", l("001", "over"), l("002", "mine")),
        )
        .unwrap();
        assert_eq!(pass(&dir), 2);
        assert_eq!(pass(&dir), 0, "a second pass finds nothing new");
        fs::write(
            dir.join(FACTS),
            format!(
                "{}{}{}",
                l("001", "over"),
                l("002", "mine"),
                l("003", "over")
            ),
        )
        .unwrap();
        assert_eq!(pass(&dir), 1);
        let text = fs::read_to_string(dir.join(OUT)).unwrap();
        assert_eq!(text.lines().count(), 3);
        assert!(text
            .lines()
            .next()
            .unwrap()
            .contains("\"verdict\":\"remove\""));
        assert!(text
            .lines()
            .nth(1)
            .unwrap()
            .contains("\"verdict\":\"keep\""));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_backlog_above_one_write_is_judged_in_full() {
        let dir = std::env::temp_dir().join(format!("sj-choice-drain-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let total = PER_PASS * 2 + 37;
        let mut text = String::new();
        for i in 0..total {
            text.push_str(&format!(
                "{{\"id\":\"{i:08}\",\"kind\":\"folder\",\"name\":\"b\",\"read\":true,\"owner\":\"over\",\"stop\":0}}\n"
            ));
        }
        fs::write(dir.join(FACTS), text).unwrap();
        assert_eq!(pass(&dir), total);
        let written = fs::read_to_string(dir.join(OUT)).unwrap();
        assert_eq!(written.lines().count(), total);
        assert_eq!(pass(&dir), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_spent_budget_stops_after_a_batch_and_the_next_call_goes_on() {
        let dir = std::env::temp_dir().join(format!("sj-choice-budget-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let total = PER_PASS * 3;
        let mut text = String::new();
        for i in 0..total {
            text.push_str(&format!(
                "{{\"id\":\"{i:08}\",\"kind\":\"folder\",\"name\":\"b\",\"read\":true,\"owner\":\"over\",\"stop\":0}}\n"
            ));
        }
        fs::write(dir.join(FACTS), text).unwrap();
        assert_eq!(pass_within(&dir, 0), PER_PASS);
        assert_eq!(pass_within(&dir, 0), PER_PASS);
        assert_eq!(pass_within(&dir, u128::MAX), PER_PASS);
        assert_eq!(
            fs::read_to_string(dir.join(OUT)).unwrap().lines().count(),
            total
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
