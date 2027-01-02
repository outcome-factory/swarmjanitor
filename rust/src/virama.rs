//! The eleven actions Virama took, as the Rust loop takes them. Each action has one name here and one place that calls
//! `note` when the running loop really does it, so a drill that plants a case and runs the loop can tell an action with
//! no caller from one that works (`chk_virama.rs`, `tests/virama_parity.rs`).
//!
//! Two of them were in no engine before: `quit-listed-apps` (the apps named in the `quitApps` setting are asked to quit
//! in the second step of a hot spell) and `run-cap` (the `kindCaps` setting limits how many runs of one kind go at once;
//! the newest over the cap are paused, and the oldest paused one comes back when a place is free). Both settings are
//! empty by default, so nothing quits or pauses until the owner lists something.

use crate::json::{self, Json};
use crate::types::Process;
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicU16, Ordering};

/// The actions of Virama, in the order of its own list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    EndDeadWork,
    QuitListedApps,
    Lower,
    Pause,
    Resume,
    RunCap,
    LeftoverTests,
    IdleToolServers,
    MemorySpellReport,
    HotReport,
    RunawayCommand,
}

/// Every action with its name, in one list: the drill walks it, and a twelfth action that is not listed here is not
/// drilled.
pub const ACTIONS: [(Action, &str); 11] = [
    (Action::EndDeadWork, "end-dead-work"),
    (Action::QuitListedApps, "quit-listed-apps"),
    (Action::Lower, "lower"),
    (Action::Pause, "pause"),
    (Action::Resume, "resume"),
    (Action::RunCap, "run-cap"),
    (Action::LeftoverTests, "leftover-test-runs"),
    (Action::IdleToolServers, "idle-tool-servers"),
    (Action::MemorySpellReport, "memory-spell-report"),
    (Action::HotReport, "hot-report"),
    (Action::RunawayCommand, "runaway-command"),
];

static SEEN: AtomicU16 = AtomicU16::new(0);

fn bit(a: Action) -> u16 {
    1 << (a as u16)
}

/// The running loop did `a` (it reached the act, not only the judge).
pub fn note(a: Action) {
    SEEN.fetch_or(bit(a), Ordering::Relaxed);
}

/// Forgets what was noted, before a drill.
pub fn reset() {
    SEEN.store(0, Ordering::Relaxed);
}

/// The names of the actions the loop has not done since `reset`.
pub fn missing() -> Vec<&'static str> {
    let seen = SEEN.load(Ordering::Relaxed);
    ACTIONS
        .iter()
        .filter(|(a, _)| seen & bit(*a) == 0)
        .map(|(_, n)| *n)
        .collect()
}

/// The action a process rule stands for, when it is one of the Virama rules that end.
pub fn action_of_rule(rule: &str) -> Option<Action> {
    match rule {
        "dead-test-runs" | "orphan-test-run" => Some(Action::LeftoverTests),
        "idle-tool-servers" | "unconnected-tool-server" => Some(Action::IdleToolServers),
        "runaway-agent-command" => Some(Action::RunawayCommand),
        _ => None,
    }
}

/// What the owner listed: the apps asked to quit and the cap of each run kind (a bulk pattern and a number, 1 or more).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Conf {
    pub quit_apps: Vec<String>,
    pub kind_caps: Vec<(String, usize)>,
}

/// The `quitApps` and `kindCaps` of `settings.json` in `dir`. A file or a part that cannot be read lists nothing, so
/// nothing is quit or paused.
pub fn read_conf(dir: &Path) -> Conf {
    let parsed = std::fs::read_to_string(dir.join("settings.json"))
        .ok()
        .and_then(|t| json::parse(&t));
    let Some(j) = parsed else {
        return Conf::default();
    };
    let quit_apps = match j.get("quitApps") {
        Some(Json::Arr(list)) => {
            let names: Vec<&str> = list.iter().filter_map(Json::as_str).collect();
            if names.len() == list.len() && names.iter().all(|n| !n.is_empty()) {
                names.into_iter().map(str::to_string).collect()
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    };
    let kind_caps = match j.get("kindCaps") {
        Some(Json::Obj(map)) => map
            .iter()
            .filter_map(|(k, v)| {
                let n = v.as_int().filter(|n| *n >= 1)?;
                Some((k.clone(), n as usize))
            })
            .collect(),
        _ => Vec::new(),
    };
    Conf {
        quit_apps,
        kind_caps,
    }
}

/// The listed apps that are open in `procs`, each once, in the list's order. An app is open when the main program of
/// its bundle runs; the user's own `~/Applications` counts as well.
pub fn open_listed(apps: &[String], procs: &[Process], home: &str) -> Vec<String> {
    let open: HashSet<String> = procs
        .iter()
        .filter_map(|p| crate::spells::app_quit(&p.command, home))
        .collect();
    let mut out: Vec<String> = Vec::new();
    for a in apps {
        if open.contains(a) && !out.contains(a) {
            out.push(a.clone());
        }
    }
    out
}

/// The apps this step never quits: Terminal may hold a person's running command, and a quit could end it.
pub const KEPT_APPS: [&str; 1] = ["Terminal"];

/// One run of a capped kind, as the look read it.
#[derive(Debug, Clone)]
pub struct CapRun {
    pub kind: String,
    pub cap: usize,
    pub root: i32,
    pub started_ms: i64,
    pub procs: Vec<Process>,
    /// Whether the run may be paused at all (no never-touch process, no lock, not watched unless allowed).
    pub pausable: bool,
}

impl CapRun {
    pub fn key(&self) -> (i32, i64) {
        (self.root, self.started_ms)
    }
}

/// What one check of the caps does: the runs to pause (newest first of those over the cap) and the runs to bring back
/// (the oldest held run of a kind with a free place, one for each kind).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct CapPlan {
    pub pause: Vec<(i32, i64)>,
    pub resume: Vec<(i32, i64)>,
}

/// The plan for `runs`, of which the keys in `held` are paused by the cap. A run paused for another reason is not in
/// `held` and takes no place. `hot` stops a run from coming back while the Mac is hot.
pub fn plan_caps(runs: &[CapRun], held: &HashSet<(i32, i64)>, hot: bool) -> CapPlan {
    let mut plan = CapPlan::default();
    let mut kinds: Vec<&str> = runs.iter().map(|r| r.kind.as_str()).collect();
    kinds.sort_unstable();
    kinds.dedup();
    for kind in kinds {
        let mine: Vec<&CapRun> = runs.iter().filter(|r| r.kind == kind).collect();
        let cap = mine[0].cap;
        let mut going: Vec<&CapRun> = mine
            .iter()
            .copied()
            .filter(|r| !held.contains(&r.key()))
            .collect();
        if going.len() > cap {
            // The newest go first; a run that may not be paused keeps its place.
            going.sort_by_key(|r| std::cmp::Reverse(r.started_ms));
            let mut over = going.len() - cap;
            for r in going.into_iter().filter(|r| r.pausable) {
                if over == 0 {
                    break;
                }
                plan.pause.push(r.key());
                over -= 1;
            }
        } else if going.len() < cap && !hot {
            let oldest = mine
                .iter()
                .filter(|r| held.contains(&r.key()))
                .min_by_key(|r| r.started_ms);
            if let Some(r) = oldest {
                plan.resume.push(r.key());
            }
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(kind: &str, cap: usize, root: i32, started_ms: i64, pausable: bool) -> CapRun {
        CapRun {
            kind: kind.into(),
            cap,
            root,
            started_ms,
            procs: Vec::new(),
            pausable,
        }
    }

    #[test]
    fn every_action_has_a_name_and_a_bit() {
        assert_eq!(ACTIONS.len(), 11);
        let mut bits = 0u16;
        for (a, _) in ACTIONS {
            bits |= bit(a);
        }
        assert_eq!(bits.count_ones(), 11);
    }

    #[test]
    fn the_newest_runs_over_the_cap_are_paused_and_a_run_that_may_not_be_keeps_its_place() {
        let runs = [
            run("k", 1, 1, 10, true),
            run("k", 1, 2, 20, false),
            run("k", 1, 3, 30, true),
        ];
        let plan = plan_caps(&runs, &HashSet::new(), false);
        assert_eq!(plan.pause, vec![(3, 30), (1, 10)]);
        assert!(plan.resume.is_empty());
    }

    #[test]
    fn the_oldest_held_run_comes_back_when_a_place_is_free_and_not_while_hot() {
        let runs = [
            run("k", 2, 1, 10, true),
            run("k", 2, 2, 20, true),
            run("k", 2, 3, 30, true),
        ];
        let held: HashSet<_> = [(2, 20), (3, 30)].into();
        let plan = plan_caps(&runs, &held, false);
        assert_eq!(plan.resume, vec![(2, 20)]);
        assert!(plan_caps(&runs, &held, true).resume.is_empty());
    }

    #[test]
    fn the_listed_apps_that_are_open_are_found_and_bad_lists_name_none() {
        let p = |c: &str| Process {
            command: c.into(),
            ..Process::default()
        };
        let procs = [p(
            "/Applications/Planted Viewer.app/Contents/MacOS/Planted Viewer",
        )];
        let apps = vec!["Planted Viewer".to_string(), "Other".to_string()];
        assert_eq!(
            open_listed(&apps, &procs, "/Users/test"),
            vec!["Planted Viewer".to_string()]
        );
        let d = std::env::temp_dir().join(format!("sj-virama-conf-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("settings.json"),
            r#"{"quitApps":["A",3],"kindCaps":{"x":2,"y":0,"z":"a"}}"#,
        )
        .unwrap();
        let c = read_conf(&d);
        assert!(c.quit_apps.is_empty());
        assert_eq!(c.kind_caps, vec![("x".to_string(), 2)]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
