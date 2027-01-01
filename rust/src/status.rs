//! The status file of a walk: `status.json` in the settings folder, in the format `src/status.mjs` writes, so the light
//! app and the outside check (`src/outside-check.mjs`) read it as they read the Node file. One row for each agent,
//! session and kind (the rule that found the folder) holds a count for each state and the first folders of each state.
//!
//! Memory is bounded, never by the number of folders: a row keeps counts and at most `LIST_MAX` paths of a state, the file
//! lists at most `LIST_TOTAL` paths of a state over all rows, and at most `ROWS_MAX` rows hold a per-folder session (a later session
//! is counted in the row of its agent and kind named `other sessions`; the fixed names `shared` and `other tool` never count against the cap). Each folder is added as the walk judges it and dropped.
//! The file goes out through `replace`, one row at a time, never as one string.
//!
//! Only the engine the setting names writes it: the loop builds a `Status` only while `settings.json` says rust.

use crate::log::{iso, json_string};
use crate::types::Verdict;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

/// The file the app reads.
pub const FILE: &str = "status.json";

/// The most folders one state of one row lists; its count holds them all.
pub const LIST_MAX: usize = 20;
/// The most folders one state lists over all rows.
pub const LIST_TOTAL: usize = 200;
/// The most rows that name a session.
pub const ROWS_MAX: usize = 200;
/// The session name of the row that holds the sessions past `ROWS_MAX`, so their bytes do not read as unknown.
pub const OVERFLOW_SESSION: &str = "other sessions";
/// The most time one status spends sizing the folders left alone.
const SIZE_BUDGET: std::time::Duration = std::time::Duration::from_millis(300);
/// How long the size of a listed folder is kept for the next walks: a walk that runs out of its budget goes on from the
/// sizes the walks before it took, so the listed folders are all sized after a few walks.
const SIZE_KEEP: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);

type SizeMemo = std::collections::HashMap<String, (u64, std::time::Instant)>;

/// The sizes taken by the walks of this process, by path. A size older than `SIZE_KEEP` goes, and the whole memo goes past 4 times the listed folders.
fn memo() -> &'static std::sync::Mutex<SizeMemo> {
    static MEMO: std::sync::OnceLock<std::sync::Mutex<SizeMemo>> = std::sync::OnceLock::new();
    MEMO.get_or_init(Default::default)
}

/// The file in the settings folder that keeps the sizes across a restart (one line each: time in ms, bytes, path).
pub const SIZES_FILE: &str = "status-sizes.txt";

fn now_unix_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

/// Takes the sizes the file holds that the memo lacks and that are under `SIZE_KEEP` old, so a restart keeps them.
fn load_sizes(file: &Path) {
    let Ok(text) = std::fs::read_to_string(file) else {
        return;
    };
    let now = now_unix_ms();
    let keep = SIZE_KEEP.as_millis();
    let mut kept = memo().lock().unwrap_or_else(|e| e.into_inner());
    for line in text.lines().take(4 * LIST_TOTAL) {
        let mut parts = line.splitn(3, '\t');
        let (Some(at), Some(n), Some(p)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let (Ok(at), Ok(n)) = (at.parse::<u128>(), n.parse::<u64>()) else {
            continue;
        };
        let age = now.saturating_sub(at);
        if age >= keep || kept.contains_key(p) {
            continue;
        }
        let Some(when) =
            std::time::Instant::now().checked_sub(std::time::Duration::from_millis(age as u64))
        else {
            continue;
        };
        kept.insert(p.to_string(), (n, when));
    }
}

/// Writes the memo to the file, whole.
fn save_sizes(file: &Path) {
    let now = now_unix_ms();
    let kept = memo().lock().unwrap_or_else(|e| e.into_inner());
    let _ = crate::replace::replace(file, |out| {
        for (p, (n, at)) in kept.iter() {
            if p.contains(['\t', '\n']) {
                continue;
            }
            let t = now.saturating_sub(at.elapsed().as_millis());
            writeln!(out, "{t}\t{n}\t{p}")?;
        }
        Ok(())
    });
}

/// The states of a folder, in the order the file writes them.
const STATES: [&str; 4] = ["clearable", "backstop", "never", "kept"];

/// The text of the Node judge's keep for a folder no owner knows and that changed lately (`BACKSTOP_KEEP`).
const BACKSTOP_WORDS: &str = "no owner is known";

type Key = (Option<String>, Option<String>, String);

#[derive(Default)]
struct Row {
    counts: [u64; 4],
    alive: u64,
    lists: [Vec<String>; 4],
    /// The bytes of the listed folders of a state that were sized, and how many were.
    bytes: [u64; 4],
    sized: [u64; 4],
}

/// The rows of one walk.
#[derive(Default)]
pub struct Status {
    rows: BTreeMap<Key, Row>,
    listed: [usize; 4],
    sessions: usize,
}

/// The state of one verdict, as `stateOf` of `src/status.mjs`: questions 5 and 6 are never cleared, a keep of the
/// question 7 that names no owner waits for the backstop, any other keep is kept, and no keep is clearable.
fn state_of(verdict: &Verdict, question: u8) -> usize {
    match verdict {
        Verdict::Remove(_) => 0,
        Verdict::Keep(why) | Verdict::Pause(why) => match question {
            7 if why.starts_with(BACKSTOP_WORDS) => 1,
            5 | 6 => 2,
            _ => 3,
        },
    }
}

impl Status {
    /// Adds one folder the judge answered. `owner` is the agent and session the owner reader named; a folder of no rule is
    /// no one's and is left out, as in Node.
    pub fn seen(
        &mut self,
        path: &str,
        rule: Option<&str>,
        owner: Option<(String, String)>,
        verdict: &Verdict,
        question: u8,
    ) {
        let state = state_of(verdict, question);
        self.add(path, rule, owner, state, state == 3 && question == 2);
    }

    /// Adds one folder the cache answered with a keep, which no judge was asked about this walk: it is kept.
    /// `owner` is what the owner reader names for it, as for `seen`.
    pub fn held(&mut self, path: &str, rule: Option<&str>, owner: Option<(String, String)>) {
        self.add(path, rule, owner, 3, false);
    }

    fn add(
        &mut self,
        path: &str,
        rule: Option<&str>,
        owner: Option<(String, String)>,
        state: usize,
        alive: bool,
    ) {
        let Some(rule) = rule else { return };
        // No owner reader knew the folder: its rule and path name the agent and session, as the Node status does.
        let (agent, session) = match owner {
            Some((a, s)) => (Some(a), Some(s)),
            None => crate::makers::folder_names(rule, path),
        };
        // A fixed name (`shared`, `other tool`) does not grow with the sessions: it never counts against the cap.
        let fixed = matches!(session.as_deref(), Some("shared" | "other tool"));
        let mut key = (agent.clone(), session, rule.to_string());
        if !fixed && !self.rows.contains_key(&key) {
            if self.sessions >= ROWS_MAX {
                key = (agent, Some(OVERFLOW_SESSION.to_string()), rule.to_string());
            } else {
                self.sessions += 1;
            }
        }
        let row = self.rows.entry(key).or_default();
        row.counts[state] += 1;
        row.alive += u64::from(alive);
        if row.lists[state].len() < LIST_MAX && self.listed[state] < LIST_TOTAL {
            row.lists[state].push(path.to_string());
            self.listed[state] += 1;
        }
    }

    /// Sizes the listed folders of all four states with `size`, as `du` counts, for at most `SIZE_BUDGET`
    /// in all: a folder inside another listed one counts once, in the outer one, and counts as sized. A folder past the
    /// budget stays unsized, so the sum is then no whole number: the readers give none until every folder has a size.
    fn size_left(&mut self, size: &dyn Fn(&Path) -> Option<u64>) {
        self.size_left_within(size, SIZE_BUDGET);
    }

    fn size_left_within(
        &mut self,
        size: &dyn Fn(&Path) -> Option<u64>,
        budget: std::time::Duration,
    ) {
        let left: std::collections::BTreeSet<String> = self
            .rows
            .values()
            .flat_map(|r| r.lists.iter().flatten().cloned())
            .collect();
        let inside = |p: &str| {
            let mut end = p.len();
            while let Some(i) = p[..end].rfind('/') {
                if i > 0 && left.contains(&p[..i]) {
                    return true;
                }
                end = i;
            }
            false
        };
        let mut kept = memo().lock().unwrap_or_else(|e| e.into_inner());
        // The budget starts once the memo is ours: a walk that waited for it still gets its whole budget.
        let start = std::time::Instant::now();
        kept.retain(|_, (_, at)| at.elapsed() < SIZE_KEEP);
        if kept.len() > 4 * LIST_TOTAL {
            kept.clear();
        }
        for row in self.rows.values_mut() {
            for state in 0..4 {
                for p in &row.lists[state] {
                    if inside(p) {
                        row.sized[state] += 1;
                    } else if let Some((n, _)) = kept.get(p) {
                        row.bytes[state] += n;
                        row.sized[state] += 1;
                    } else if start.elapsed() < budget {
                        if let Some(n) = size(Path::new(p)) {
                            kept.insert(p.clone(), (n, std::time::Instant::now()));
                            row.bytes[state] += n;
                            row.sized[state] += 1;
                        }
                    }
                }
            }
        }
    }

    /// Writes `status.json` whole in `dir`, with `at` the time in milliseconds. A file that cannot be written is left as it was.
    pub fn write(
        &mut self,
        dir: &Path,
        at_ms: i64,
        size: &dyn Fn(&Path) -> Option<u64>,
    ) -> std::io::Result<()> {
        load_sizes(&dir.join(SIZES_FILE));
        self.size_left(size);
        save_sizes(&dir.join(SIZES_FILE));
        let silent = carried_silent(&dir.join(FILE));
        crate::replace::replace(&dir.join(FILE), |out| {
            write!(out, "{{\"at\":\"{}\",\"rows\":[", iso(at_ms))?;
            for (i, (key, row)) in self.rows.iter().enumerate() {
                let mut line = String::new();
                if i > 0 {
                    line.push(',');
                }
                row_json(key, row, &mut line);
                out.write_all(line.as_bytes())?;
            }
            out.write_all(b"]")?;
            if let Some(list) = &silent {
                write!(out, ",\"silent\":{list}")?;
            }
            out.write_all(b"}\n")
        })
    }
}

/// The `"silent":[...]` list the hourly look of the checks left in the old file (its last key, in its last 2 KiB), so a walk does not drop it.
/// Only a list of short plain names is carried; anything else is dropped.
fn carried_silent(file: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(file).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(2048))).ok()?;
    let mut tail = String::new();
    f.read_to_string(&mut tail).ok()?;
    let at = tail.rfind(",\"silent\":[")? + ",\"silent\":".len();
    let end = at + tail[at..].find(']')? + 1;
    let list = &tail[at..end];
    let plain = list[1..list.len() - 1]
        .chars()
        .all(|c| c.is_ascii_lowercase() || c == '-' || c == '"' || c == ',');
    (plain && list.len() > 2).then(|| list.to_string())
}

fn opt(v: &Option<String>, out: &mut String) {
    match v {
        Some(s) => json_string(s, out),
        None => out.push_str("null"),
    }
}

fn row_json(key: &Key, row: &Row, out: &mut String) {
    out.push_str("{\"agent\":");
    opt(&key.0, out);
    out.push_str(",\"session\":");
    opt(&key.1, out);
    out.push_str(",\"kind\":");
    json_string(&key.2, out);
    let pairs = |n: &[u64; 4]| {
        STATES
            .iter()
            .zip(n)
            .map(|(s, n)| format!("\"{s}\":{n}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    out.push_str(",\"counts\":{");
    out.push_str(
        &STATES
            .iter()
            .zip(row.counts)
            .map(|(s, n)| format!("\"{s}\":{n}"))
            .collect::<Vec<_>>()
            .join(","),
    );
    out.push_str(&format!(
        "}},\"alive\":{},\"bytes\":{{{}}},\"sized\":{{{}}}",
        row.alive,
        pairs(&row.bytes),
        pairs(&row.sized)
    ));
    // The lists are capped and `bytes` sum the listed folders only: the space check compares such a row by its listed folders.
    out.push_str(",\"bytesOf\":\"listed\"");
    for (s, list) in STATES.iter().zip(&row.lists) {
        out.push_str(&format!(",\"{s}\":["));
        for (i, p) in list.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            json_string(p, out);
        }
        out.push(']');
    }
    out.push_str(",\"reasons\":[],\"why\":{");
    for (i, (s, list)) in STATES.iter().zip(&row.lists).enumerate() {
        if i > 0 {
            out.push(',');
        }
        let nulls = vec!["null"; list.len()].join(",");
        out.push_str(&format!("\"{s}\":[{nulls}]"));
    }
    out.push_str("}}");
}

/// A shared handle on the walk's `Status`, so the walk's several steps add to one. Off (the default) it holds nothing and
/// every call does nothing: a walk of an engine the setting does not name keeps no status.
#[derive(Clone, Default)]
pub struct Sink(Option<std::rc::Rc<std::cell::RefCell<Status>>>);

impl Sink {
    pub fn on() -> Sink {
        Sink(Some(Default::default()))
    }

    pub fn seen(
        &self,
        path: &str,
        rule: Option<&str>,
        owner: Option<(String, String)>,
        verdict: &Verdict,
        question: u8,
    ) {
        if let Some(s) = &self.0 {
            s.borrow_mut().seen(path, rule, owner, verdict, question);
        }
    }

    /// `owner` is asked only when the sink is on and the folder has a rule.
    pub fn held(
        &self,
        path: &str,
        rule: Option<&str>,
        owner: impl FnOnce() -> Option<(String, String)>,
    ) {
        if let (Some(s), Some(_)) = (&self.0, rule) {
            s.borrow_mut().held(path, rule, owner());
        }
    }

    /// Writes the file when the sink is on.
    pub fn write(&self, dir: &Path, at_ms: i64, size: &dyn Fn(&Path) -> Option<u64>) -> bool {
        self.0
            .as_ref()
            .is_some_and(|s| s.borrow_mut().write(dir, at_ms, size).is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remove_is_clearable_and_a_keep_is_by_its_question() {
        assert_eq!(state_of(&Verdict::Remove("x".into()), 0), 0);
        assert_eq!(
            state_of(&Verdict::keep("no owner is known and it changed"), 7),
            1
        );
        assert_eq!(state_of(&Verdict::keep("protected"), 5), 2);
        assert_eq!(state_of(&Verdict::keep("alive"), 2), 3);
    }

    #[test]
    fn lists_and_rows_stay_bounded() {
        let mut s = Status::default();
        for i in 0..1000 {
            s.seen(
                &format!("/p/{i}"),
                Some("r"),
                Some(("a".into(), format!("s{i}"))),
                &Verdict::Remove("x".into()),
                0,
            );
        }
        assert!(s.rows.len() <= ROWS_MAX + 1);
        assert!(s.rows.keys().all(|k| k.1.is_some()));
        assert!(s.listed[0] <= LIST_TOTAL);
        let total: u64 = s.rows.values().map(|r| r.counts[0]).sum();
        assert_eq!(total, 1000);
    }

    /// Each kind of folder with no owner answer names the agent and session the Node status names for it
    /// (`test/fixtures/status-kinds-no-owner.json` holds the Node answers, read back by the Node test too).
    #[test]
    fn folders_with_no_owner_answer_name_the_agent_and_session_the_node_status_names() {
        let text = include_str!("../../test/fixtures/status-kinds-no-owner.json");
        let want = crate::json::parse(text).expect("fixture");
        let mut s = Status::default();
        for f in want.arr() {
            let (kind, path) = (
                f.get("kind").unwrap().as_str().unwrap(),
                f.get("path").unwrap().as_str().unwrap(),
            );
            s.seen(path, Some(kind), None, &Verdict::keep("in use"), 3);
        }
        assert_eq!(s.rows.len(), want.arr().len());
        for f in want.arr() {
            let (kind, path) = (
                f.get("kind").unwrap().as_str().unwrap(),
                f.get("path").unwrap().as_str().unwrap(),
            );
            let name = |k: &str| f.get(k).and_then(|v| v.as_str()).map(String::from);
            let key = (name("agent"), name("session"), kind.to_string());
            let row = s
                .rows
                .get(&key)
                .unwrap_or_else(|| panic!("no row for {kind} {path}"));
            assert!(row.lists[3].iter().any(|p| p == path), "{kind} {path}");
        }
    }

    /// Past the row cap, shared and unnamed kinds keep their fixed session and no row has a null session, so the
    /// session view's unknown share stays small.
    #[test]
    fn fixed_names_survive_the_row_cap_and_no_session_is_null() {
        let mut s = Status::default();
        for i in 0..250 {
            s.seen(
                &format!("/tmp/session-scratch/s{i}"),
                Some("session-scratch"),
                Some(("a".into(), format!("s{i}"))),
                &Verdict::Remove("x".into()),
                0,
            );
        }
        s.seen(
            "/c/dev-caches",
            Some("dev-caches"),
            None,
            &Verdict::keep("in use"),
            3,
        );
        s.seen(
            "/c/chrome-copies/x",
            Some("chrome-copies"),
            None,
            &Verdict::keep("in use"),
            3,
        );
        assert!(s.rows.len() <= ROWS_MAX + 3);
        for kind in ["dev-caches", "chrome-copies"] {
            let rows: Vec<_> = s.rows.keys().filter(|k| k.2 == kind).collect();
            assert_eq!(rows.len(), 1, "{kind}");
            assert_eq!(rows[0].1.as_deref(), Some("shared"), "{kind}");
        }
        assert!(s.rows.keys().all(|k| k.1.is_some()));
        let over = s
            .rows
            .keys()
            .find(|k| k.1.as_deref() == Some(OVERFLOW_SESSION));
        assert_eq!(s.rows[over.unwrap()].counts[0], 50);
    }

    #[test]
    fn a_folder_of_no_rule_is_left_out() {
        let mut s = Status::default();
        s.seen("/p", None, None, &Verdict::Remove("x".into()), 0);
        assert!(s.rows.is_empty());
    }

    #[test]
    fn a_write_keeps_the_silent_list_of_the_hourly_look() {
        let dir = std::env::temp_dir().join(format!("sj-status-silent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(FILE),
            "{\"at\":\"x\",\"rows\":[],\"silent\":[\"split\",\"help\"]}\n",
        )
        .unwrap();
        let mut s = Status::default();
        s.write(&dir, 0, &|_| None).unwrap();
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(
            text.ends_with("],\"silent\":[\"split\",\"help\"]}\n"),
            "{text}"
        );
        // a second write carries it on, and a list with odd characters is dropped
        s.write(&dir, 0, &|_| None).unwrap();
        assert!(std::fs::read_to_string(dir.join(FILE))
            .unwrap()
            .contains("\"silent\""));
        std::fs::write(dir.join(FILE), "{\"rows\":[],\"silent\":[\"a\\\"b\"]}\n").unwrap();
        s.write(&dir, 0, &|_| None).unwrap();
        assert!(!std::fs::read_to_string(dir.join(FILE))
            .unwrap()
            .contains("silent"));
        std::fs::remove_dir_all(&dir).ok();
    }

    fn sized_of(s: &Status) -> (u64, u64) {
        s.rows
            .values()
            .fold((0, 0), |(b, n), r| (b + r.bytes[3], n + r.sized[3]))
    }

    #[test]
    fn a_walk_that_runs_out_of_time_goes_on_from_the_sizes_of_the_walks_before() {
        let walk = || {
            let mut s = Status::default();
            for p in ["/memo-t/a", "/memo-t/b"] {
                s.seen(p, Some("r"), None, &Verdict::keep("alive"), 2);
            }
            s.seen(
                "/memo-t/x",
                Some("r"),
                Some(("a".into(), "s".into())),
                &Verdict::keep("alive"),
                2,
            );
            s
        };
        // The first walk can size only /memo-t/x, so it leaves two folders unsized...
        let mut first = walk();
        first.size_left(&|p| (p == Path::new("/memo-t/x")).then_some(5));
        assert_eq!(sized_of(&first), (5, 1));
        // ...and the next walk, which can size nothing, still has the size the first one took.
        let mut next = walk();
        next.size_left(&|_| None);
        assert_eq!(sized_of(&next), (5, 1));
    }

    #[test]
    fn every_listed_folder_is_sized_after_a_few_walks_and_the_three_space_views_pass() {
        let dir = std::env::temp_dir().join(format!("sj-status-sz-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let folders: Vec<String> = (0..12)
            .map(|i| {
                let f = dir.join(format!("f{i}"));
                std::fs::create_dir_all(&f).unwrap();
                std::fs::write(f.join("x"), vec![1u8; 1000 + i]).unwrap();
                f.to_string_lossy().into_owned()
            })
            .collect();
        let slow = |p: &Path| {
            std::thread::sleep(std::time::Duration::from_millis(5));
            crate::clean::tree_bytes(p)
        };
        // A walk sizes about 2 folders in its budget, so 12 folders take at most 12 walks, and the sizes carry over.
        let mut walks = 0;
        loop {
            walks += 1;
            let mut s = Status::default();
            for p in &folders {
                s.held(
                    p,
                    Some("session-scratch"),
                    Some(("agent-q".into(), "sess-q".into())),
                );
            }
            s.size_left_within(&slow, std::time::Duration::from_millis(8));
            let (_, n) = sized_of(&s);
            if n == 12 {
                // The write of the next walk takes every size from the walks before.
                let mut last = Status::default();
                for p in &folders {
                    last.held(
                        p,
                        Some("session-scratch"),
                        Some(("agent-q".into(), "sess-q".into())),
                    );
                }
                last.write(&dir, 1_767_000_000_000, &|_| None).unwrap();
                break;
            }
            assert!(walks < 12, "still {n} sized after {walks} walks");
        }
        assert!(
            walks > 1,
            "the budget never ran out, the test shows nothing"
        );
        let got = crate::chk_scores::space_check(
            &dir,
            1_767_000_060_000,
            &mut |p| crate::clean::tree_bytes(Path::new(p)).map(|b| b as f64),
            &mut |_, _| false,
        )
        .expect("a status that reads");
        assert_eq!(got.0.len(), 3);
        for r in &got.0 {
            assert!(r.ok, "{}: {} of {}", r.case, r.view_bytes, r.measured_bytes);
        }
        std::fs::remove_dir_all(&dir).ok();
    }
    #[test]
    fn a_row_with_more_folders_than_its_list_holds_passes_the_three_space_views() {
        let dir = std::env::temp_dir().join(format!("sj-status-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = Status::default();
        for i in 0..(LIST_MAX + 5) {
            let f = dir.join(format!("f{i}"));
            std::fs::create_dir_all(&f).unwrap();
            std::fs::write(f.join("x"), vec![1u8; 2000 + i]).unwrap();
            s.held(
                &f.to_string_lossy(),
                Some("session-scratch"),
                Some(("agent-q".into(), "sess-q".into())),
            );
        }
        s.write(&dir, 1_767_000_000_000, &crate::clean::tree_bytes)
            .unwrap();
        let got = crate::chk_scores::space_check(
            &dir,
            1_767_000_060_000,
            &mut |p| crate::clean::tree_bytes(Path::new(p)).map(|b| b as f64),
            &mut |_, _| false,
        )
        .expect("a status that reads");
        for r in &got.0 {
            assert!(r.view_bytes > 0.0, "{}: nothing compared", r.case);
            assert!(r.unknown_pct <= 10.0, "{}: {}", r.case, r.unknown_pct);
            assert!(r.ok, "{}: {} of {}", r.case, r.view_bytes, r.measured_bytes);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn sizes_of_all_four_states_survive_a_restart_and_every_listed_folder_is_sized() {
        let dir = std::env::temp_dir().join(format!("sj-status-rs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let folders: Vec<String> = (0..8)
            .map(|i| {
                let f = dir.join(format!("g{i}"));
                std::fs::create_dir_all(&f).unwrap();
                std::fs::write(f.join("x"), vec![1u8; 3000 + i]).unwrap();
                f.to_string_lossy().into_owned()
            })
            .collect();
        let verdicts = [
            (Verdict::Remove("r".into()), 2u8),
            (Verdict::keep("no owner is known"), 7),
            (Verdict::keep("never"), 5),
            (Verdict::keep("alive"), 2),
        ];
        let slow = |p: &Path| {
            std::thread::sleep(std::time::Duration::from_millis(40));
            crate::clean::tree_bytes(p)
        };
        let fresh = || {
            let mut s = Status::default();
            for (i, p) in folders.iter().enumerate() {
                let (v, q) = &verdicts[i % 4];
                s.seen(
                    p,
                    Some("session-scratch"),
                    Some(("agent-q".into(), "sess-q".into())),
                    v,
                    *q,
                );
            }
            s
        };
        let forget = || {
            memo()
                .lock()
                .unwrap()
                .retain(|p, _| !p.starts_with(dir.to_str().unwrap()))
        };
        let mut walks = 0;
        loop {
            walks += 1;
            // A restart: the process memory is gone, only the file stays.
            forget();
            let mut s = fresh();
            load_sizes(&dir.join(SIZES_FILE));
            s.size_left_within(&slow, std::time::Duration::from_millis(100));
            save_sizes(&dir.join(SIZES_FILE));
            let n: u64 = s.rows.values().flat_map(|r| r.sized).sum();
            if n == 8 {
                break;
            }
            assert!(walks < 8, "still {n} of 8 sized after {walks} walks");
        }
        assert!(
            walks > 1,
            "the budget never ran out, the test shows nothing"
        );
        forget();
        fresh().write(&dir, 1_767_000_000_000, &|_| None).unwrap();
        let got = crate::chk_scores::space_check(
            &dir,
            1_767_000_060_000,
            &mut |p| crate::clean::tree_bytes(Path::new(p)).map(|b| b as f64),
            &mut |_, _| false,
        )
        .expect("a status that reads");
        for r in &got.0 {
            assert!(r.view_bytes > 0.0, "{}: nothing compared", r.case);
            assert!(r.unknown_pct <= 10.0);
            assert!(r.ok, "{}: {} of {}", r.case, r.view_bytes, r.measured_bytes);
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
