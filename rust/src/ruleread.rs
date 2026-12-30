//! What the loop reads for the process rules: the user's `rules.json` (switches, marks, protected apps), the quiet time
//! of each process from its CPU time across looks, and the pids of the launchd jobs. Each part that cannot be read
//! stays unread, and the rule then keeps its item. It starts no program.

use crate::json::{self, Json};
use crate::types::Process;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// A CPU time that grew by at least this many milliseconds between two looks counts as activity (`activityMs`).
pub const ACTIVITY_MS: u64 = 200;

/// The three rules that lower, pause and resume a bulk run.
pub const BULK_RULES: [&str; 3] = ["lower-bulk-work", "pause-bulk-work", "resume-bulk-work"];

/// What `rules.json` says to the loop.
#[derive(Debug, Clone, Default)]
pub struct RuleConf {
    pub user_apps: Vec<String>,
    /// Rules the user switched off, and rules whose numbers the user changed: this part reads the shipped numbers only,
    /// so it leaves such a rule to the Node engine.
    pub off: HashSet<String>,
    /// The never-touch list of each rule other than the bulk ones that has one, read as patterns.
    pub never_touch: HashMap<String, crate::bulk::NeverList>,
    /// The lists of each bulk rule the user set marks for; a rule not here has the shipped (empty) lists.
    pub bulk: HashMap<String, crate::bulk::Marks>,
}

/// A list mark as text. A value that is no text cannot be read: it is a pattern no list parses, so the rule keeps.
fn list_text(v: &Json) -> String {
    v.as_str().map_or_else(|| "(".to_string(), str::to_string)
}

fn bulk_marks(marks: &[(String, Json)]) -> crate::bulk::Marks {
    let mut m = crate::bulk::Marks::default();
    for (k, v) in marks {
        match k.as_str() {
            "bulk" => m.bulk = list_text(v),
            "neverTouch" => m.never_touch = list_text(v),
            "lowerOnly" => m.lower_only = Some(list_text(v)),
            "lowerOnlyUnder" => m.lower_only_under = list_text(v),
            "pauseForeground" => m.pause_foreground = v.as_bool() == Some(true),
            _ => {}
        }
    }
    m
}

/// The conf in the text of `rules.json`; `None` when it is not an object.
pub fn parse_conf(src: &str) -> Option<RuleConf> {
    let j = json::parse(src)?;
    let Json::Obj(map) = &j else {
        return None;
    };
    let mut conf = RuleConf {
        user_apps: crate::lookconf::protected_of(&j),
        ..RuleConf::default()
    };
    for (name, v) in map {
        if name == "protected" {
            continue;
        }
        if v.get("on").and_then(Json::as_bool) == Some(false) {
            conf.off.insert(name.clone());
        }
        let Some(Json::Obj(marks)) = v.get("marks") else {
            continue;
        };
        if marks.is_empty() {
            continue;
        }
        if BULK_RULES.contains(&name.as_str()) {
            conf.bulk.insert(name.clone(), bulk_marks(marks));
            continue;
        }
        if let Some((_, val)) = marks.iter().find(|(k, _)| k == "neverTouch") {
            conf.never_touch
                .insert(name.clone(), crate::bulk::NeverList::read(&list_text(val)));
        }
        if marks.iter().any(|(k, _)| k != "neverTouch") {
            conf.off.insert(name.clone());
        }
    }
    Some(conf)
}

/// The conf of the settings folder. No file is the shipped state; a file that cannot be read is `None`.
pub fn read_conf(dir: &Path) -> Option<RuleConf> {
    match std::fs::read_to_string(dir.join("rules.json")) {
        Ok(t) => parse_conf(&t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(RuleConf::default()),
        Err(_) => None,
    }
}

/// How long each process has been quiet, from its CPU time at each look. A process seen for the first time is not
/// quiet yet: nothing is known of what it did before.
#[derive(Debug, Default)]
pub struct Quiet {
    seen: HashMap<(i32, i64), (u64, i64)>,
}

impl Quiet {
    /// Takes one look at `all` at `now_ms`; gives the quiet milliseconds of each process.
    pub fn look(&mut self, all: &[Process], now_ms: i64) -> HashMap<i32, i64> {
        let live: HashSet<(i32, i64)> = all.iter().map(|p| (p.pid, p.started_ms)).collect();
        self.seen.retain(|k, _| live.contains(k));
        let mut out = HashMap::new();
        for p in all {
            let e = self
                .seen
                .entry((p.pid, p.started_ms))
                .or_insert((p.cpu_ms, now_ms));
            if p.cpu_ms.saturating_sub(e.0) >= ACTIVITY_MS {
                e.1 = now_ms;
            }
            e.0 = p.cpu_ms;
            out.insert(p.pid, now_ms - e.1);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_conf_names_switched_off_rules_changed_marks_and_never_touch_lists() {
        let c = parse_conf(
            r#"{"protected":["Notes"],"orphan-test-run":{"on":false},
            "idle-simulator":{"marks":{"idleMinutes":5}},
            "dead-test-runs":{"marks":{"neverTouch":"foo"}},
            "lower-bulk-work":{"marks":{"bulk":"x"}}}"#,
        )
        .unwrap();
        assert_eq!(c.user_apps, ["Notes"]);
        assert!(c.off.contains("orphan-test-run") && c.off.contains("idle-simulator"));
        assert!(!c.off.contains("dead-test-runs") && !c.off.contains("lower-bulk-work"));
        assert!(c.never_touch["dead-test-runs"].matches("a foo b"));
        assert!(!c.never_touch["dead-test-runs"].matches("a bar b"));
        assert_eq!(c.bulk["lower-bulk-work"].bulk, "x");
        assert!(parse_conf("[]").is_none() && parse_conf("nope").is_none());
        assert!(parse_conf("{}").unwrap().never_touch.is_empty());
        // A list that is no text, or a pattern this matcher does not read, keeps every process.
        let odd = parse_conf(
            r#"{"idle-tool-servers":{"marks":{"neverTouch":5}},"dead-test-runs":{"marks":{"neverTouch":"a{2}"}}}"#,
        )
        .unwrap();
        assert!(odd.never_touch["idle-tool-servers"].matches("x"));
        assert!(odd.never_touch["dead-test-runs"].matches("x"));
    }

    #[test]
    fn a_process_is_quiet_from_its_first_look_until_its_cpu_time_moves() {
        let p = |cpu| Process {
            pid: 5,
            started_ms: 1,
            cpu_ms: cpu,
            ..Process::default()
        };
        let mut q = Quiet::default();
        assert_eq!(q.look(&[p(100)], 1_000)[&5], 0);
        assert_eq!(q.look(&[p(150)], 61_000)[&5], 60_000);
        assert_eq!(q.look(&[p(900)], 121_000)[&5], 0);
        assert!(q.look(&[], 130_000).is_empty());
    }
}
