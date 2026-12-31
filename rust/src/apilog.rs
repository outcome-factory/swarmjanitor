//! What the API reads from the engine logs (`engine.log` and `rust.log`, each with its `.1`): the port of `src/after.mjs`
//! and `src/help.mjs`, so the scorecard, the help numbers, the counts and the cleared lines are the same numbers
//! `swarmjanitor report --since` works out. A line is read one at a time and only what a number needs is kept, so a log of
//! 5 MB is never held whole. A number the log does not hold is `None`, never zero.

use crate::cli::parse_iso;
use crate::json::{parse, Json};
use std::collections::{HashMap, HashSet};
use std::io::BufRead;
use std::path::Path;

pub const HOUR_MS: i64 = 3_600_000;
pub const DAY_MS: i64 = 86_400_000;
/// An ended process that is seen again this soon was a respawn (`BACK_MS` of `src/after.mjs`).
const BACK_MS: i64 = 600_000;
/// The most act lines kept; an older one past it is dropped, so the memory of a read is bounded.
const ACTS_MAX: usize = 40_000;
/// A line longer than this is not read.
const LINE_MAX: usize = 64 * 1024;

#[derive(Clone, Copy)]
pub struct Win {
    pub from: i64,
    pub to: i64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum What {
    Remove,
    End,
    Pause,
    Other,
}

pub struct Act {
    pub what: What,
    pub done: bool,
    pub process: bool,
    pub rule: String,
    pub target: Option<String>,
    pub bytes: Option<f64>,
    pub mb: Option<f64>,
    pub cpu: Option<f64>,
    /// app, company, type, source, agent, session
    pub dims: [Option<String>; 6],
}

pub struct Spell {
    pub start: i64,
    pub end: i64,
    pub start_s: String,
    pub end_s: String,
}

pub enum K {
    Act(Box<Act>),
    Mem(Spell),
    Cpu(Spell),
    Disk(f64),
    Alert,
    Canary {
        planted: f64,
        lost: usize,
    },
    SelfLine {
        rust: bool,
        mem: Option<f64>,
        rss: Option<f64>,
        cpu: Option<f64>,
    },
    Respawn(String),
}

pub struct Ev {
    pub t: i64,
    pub k: K,
}

pub struct Log {
    pub evs: Vec<Ev>,
    /// For each window, the hours (counted from its start) in which a line of the log falls.
    pub hours: Vec<HashSet<i64>>,
    /// Whether an act line of an engine in `evs` is a winner (`wonLines`), by position in `evs`.
    pub won: Vec<bool>,
}

fn num(v: Option<&Json>) -> Option<f64> {
    v.and_then(Json::as_f64).filter(|n| n.is_finite())
}

fn text(v: Option<&Json>) -> Option<String> {
    v.and_then(Json::as_str).map(str::to_string)
}

fn spell(v: &Json) -> Option<Spell> {
    let (start_s, end_s) = (v.get("start")?.as_str()?, v.get("end")?.as_str()?);
    Some(Spell {
        start: parse_iso(start_s)?,
        end: parse_iso(end_s)?,
        start_s: start_s.to_string(),
        end_s: end_s.to_string(),
    })
}

/// The time of a line without reading all of it: the first `"at":"` and the 24 characters after it.
fn quick_at(line: &str) -> Option<i64> {
    let i = line.find("\"at\":\"")? + 6;
    parse_iso(line.get(i..i + 24)?)
}

fn read_line_events(v: &Json, t: i64, from_node: bool, out: &mut Vec<Ev>) {
    if let Some(a) = v.get("act").filter(|a| a.is_object()) {
        let what = match a.get("act").and_then(Json::as_str) {
            Some("remove") => What::Remove,
            Some("end") => What::End,
            Some("pause") => What::Pause,
            _ => What::Other,
        };
        let maker = a.get("maker");
        let dim = |k: &str| {
            maker
                .and_then(|m| m.get(k))
                .and_then(Json::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        out.push(Ev {
            t,
            k: K::Act(Box::new(Act {
                what,
                done: a.get("done").and_then(Json::as_bool) == Some(true),
                process: a.get("subject").and_then(Json::as_str) == Some("process"),
                rule: text(a.get("rule")).unwrap_or_default(),
                target: a
                    .get("target")
                    .filter(|t| !matches!(t, Json::Null))
                    .map(|t| match t {
                        Json::Str(s) => s.clone(),
                        other => other.render(),
                    }),
                bytes: num(a.get("freedBytes")),
                mb: num(a.get("freedMb")),
                cpu: num(a.get("freedCpuPct")),
                dims: [
                    dim("app"),
                    dim("company"),
                    dim("type"),
                    dim("source"),
                    dim("agent"),
                    dim("session"),
                ],
            })),
        });
    }
    if let Some(s) = v.get("memorySpell").and_then(spell) {
        out.push(Ev { t, k: K::Mem(s) });
    }
    if let Some(s) = v.get("cpuSpell").and_then(spell) {
        out.push(Ev { t, k: K::Cpu(s) });
    }
    if let Some(s) = v.get("self").filter(|s| s.is_object()) {
        out.push(Ev {
            t,
            k: K::SelfLine {
                rust: v.get("engine").and_then(Json::as_str) == Some("rust"),
                mem: num(s.get("peakMb")).or_else(|| num(s.get("rssMb"))),
                rss: num(s.get("rssMb")),
                cpu: num(s.get("cpuPct")),
            },
        });
    }
    if !from_node {
        return;
    }
    if let Some(b) = num(v.get("disk").and_then(|d| d.get("lowestBytes"))) {
        out.push(Ev { t, k: K::Disk(b) });
    }
    if v.get("alert")
        .is_some_and(|a| !matches!(a, Json::Null | Json::Bool(false)))
    {
        out.push(Ev { t, k: K::Alert });
    }
    if let Some(c) = v.get("canary") {
        if let Some(planted) = num(c.get("planted")) {
            let lost = c.get("lost").map_or(0, |l| l.arr().len());
            out.push(Ev {
                t,
                k: K::Canary { planted, lost },
            });
        }
    }
    if v.get("relief").and_then(Json::as_str) == Some("respawning") {
        if let Some(n) = v.get("name").and_then(Json::as_str) {
            out.push(Ev {
                t,
                k: K::Respawn(crate::names::label_here(n)),
            });
        }
    }
}

const NODE_KEYS: [&str; 7] = [
    "\"act\"",
    "Spell\"",
    "\"self\"",
    "\"disk\"",
    "\"alert\"",
    "\"canary\"",
    "\"relief\"",
];
const RUST_KEYS: [&str; 3] = ["\"act\"", "Spell\"", "\"self\""];

/// Reads one log file: every line counts for the hours of the windows when `all` is set (Node's log); only an act,
/// spell or `self` line of the Rust log is read (`readEngineLog`).
fn read_file(path: &Path, all: bool, wins: &[Win], log: &mut Log) {
    let Ok(f) = std::fs::File::open(path) else {
        return;
    };
    let mut r = std::io::BufReader::with_capacity(16 * 1024, f);
    let mut line = String::new();
    loop {
        line.clear();
        match r.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if line.len() > LINE_MAX {
            continue;
        }
        let keys: &[&str] = if all { &NODE_KEYS } else { &RUST_KEYS };
        let wanted = keys.iter().any(|k| line.contains(k));
        let mut evs = Vec::new();
        let mut t = None;
        if wanted {
            if let Some(v @ Json::Obj(_)) = parse(line.trim()) {
                t = v.get("at").and_then(Json::as_str).and_then(parse_iso);
                if let Some(t) = t {
                    read_line_events(&v, t, all, &mut evs);
                }
            }
        } else if all {
            t = quick_at(&line);
        }
        // A line of the Rust log that holds none of the kept parts is not a line of the engine log.
        let Some(t) = t else { continue };
        if !all && evs.is_empty() {
            continue;
        }
        for (i, w) in wins.iter().enumerate() {
            if t >= w.from && t < w.to {
                log.hours[i].insert((t - w.from) / HOUR_MS);
            }
        }
        log.evs.extend(evs);
    }
}

/// The engine log of `dir` as `readEngineLog` gives it, for the windows `wins`.
pub fn read(dir: &Path, wins: &[Win]) -> Log {
    let mut log = Log {
        evs: Vec::new(),
        hours: vec![HashSet::new(); wins.len()],
        won: Vec::new(),
    };
    read_file(&dir.join("engine.log.1"), true, wins, &mut log);
    read_file(&dir.join("engine.log"), true, wins, &mut log);
    let node = log.evs.len();
    read_file(&dir.join("rust.log.1"), false, wins, &mut log);
    read_file(&dir.join("rust.log"), false, wins, &mut log);
    if log.evs.len() > node {
        // Both engines' lines, oldest first; the order of the files breaks a tie.
        log.evs.sort_by_key(|e| e.t);
    }
    let acts = log.evs.iter().filter(|e| matches!(e.k, K::Act(_))).count();
    if acts > ACTS_MAX {
        let mut drop = acts - ACTS_MAX;
        log.evs.retain(|e| {
            if drop > 0 && matches!(e.k, K::Act(_)) {
                drop -= 1;
                false
            } else {
                true
            }
        });
    }
    log.won = won_flags(&log.evs);
    log
}

/// The thing an ended process was named, as `respawned` of `wonLines` reads it: `123 (name)` gives `name`.
fn respawn_name(target: &str) -> &str {
    let rest = target.trim_start_matches(|c: char| c.is_ascii_digit());
    if rest.len() == target.len() {
        return target;
    }
    let rest = rest.trim_start();
    match rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        Some(inner) => inner,
        None => target,
    }
}

fn came_back_key(a: &Act) -> String {
    let target = a.target.as_deref().unwrap_or("undefined");
    if a.process {
        format!(
            "process:{}:{}",
            a.rule,
            target
                .trim_start_matches(|c: char| c.is_ascii_digit())
                .trim_start()
        )
    } else {
        format!("folder:{target}")
    }
}

/// For each event, whether it is an act line that won something (`wonLines`): done, not a thing that came back within
/// a day, and not an ended process that respawned within ten minutes.
fn won_flags(evs: &[Ev]) -> Vec<bool> {
    let mut idx: Vec<usize> = (0..evs.len())
        .filter(|&i| matches!(&evs[i].k, K::Act(a) if a.done && matches!(a.what, What::Remove | What::End)))
        .collect();
    idx.sort_by_key(|&i| evs[i].t);
    let mut back = HashSet::new();
    let mut next: HashMap<String, i64> = HashMap::new();
    for &i in idx.iter().rev() {
        let K::Act(a) = &evs[i].k else { continue };
        let key = came_back_key(a);
        if let Some(&later) = next.get(&key) {
            if later - evs[i].t <= DAY_MS {
                back.insert(i);
            }
        }
        next.insert(key, evs[i].t);
    }
    let backs: Vec<(&str, i64)> = evs
        .iter()
        .filter_map(|e| match &e.k {
            K::Respawn(n) => Some((n.as_str(), e.t)),
            _ => None,
        })
        .collect();
    evs.iter()
        .enumerate()
        .map(|(i, e)| match &e.k {
            K::Act(a) if a.done && !back.contains(&i) => {
                if a.what == What::End {
                    let name = respawn_name(a.target.as_deref().unwrap_or("undefined"));
                    !backs
                        .iter()
                        .any(|(n, t)| *n == name && *t >= e.t && *t - e.t <= BACK_MS)
                } else {
                    true
                }
            }
            _ => false,
        })
        .collect()
}

fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

pub struct Point {
    pub kind: &'static str,
    pub start: String,
    pub end: String,
    pub seconds: i64,
    pub at: i64,
}

/// The spells of `kind` (memory or cpu) that touch the window, the seconds cut to it, oldest first (`spellPoints`).
pub fn spell_points(log: &Log, kind: &'static str, w: Win) -> Vec<Point> {
    let mut list: Vec<&Spell> = log
        .evs
        .iter()
        .filter_map(|e| match (&e.k, kind) {
            (K::Mem(s), "memory") | (K::Cpu(s), "cpu") => Some(s),
            _ => None,
        })
        .filter(|s| s.start < w.to && s.end >= w.from)
        .collect();
    list.sort_by_key(|s| s.start);
    let mut kept: Vec<&Spell> = Vec::new();
    let mut out = Vec::new();
    for p in list {
        // A spell both engines saw is one spell: of two with the start and the end within 2 seconds, count one.
        let mut twin = false;
        for k in kept.iter().rev() {
            if k.start < p.start - 2000 {
                break;
            }
            if (k.end - p.end).abs() <= 2000 {
                twin = true;
                break;
            }
        }
        if twin {
            continue;
        }
        kept.push(p);
        out.push(Point {
            kind,
            start: p.start_s.clone(),
            end: p.end_s.clone(),
            seconds: js_round((p.end.min(w.to) - p.start.max(w.from)) as f64 / 1000.0) as i64,
            at: p.start,
        });
    }
    out
}

/// The hours of the window that hold a line or that a spell spans (`coveredHoursOf`).
fn covered_hours(log: &Log, i: usize, w: Win, spans: &[(i64, i64)]) -> usize {
    let mut hours = log.hours[i].clone();
    for &(s, e) in spans {
        let last = (e.min(w.to - 1) - w.from).div_euclid(HOUR_MS);
        let mut h = (s.max(w.from) - w.from).div_euclid(HOUR_MS);
        while h <= last {
            hours.insert(h);
            h += 1;
        }
    }
    hours.len()
}

pub struct After {
    pub covered: bool,
    pub hours: usize,
    pub right: f64,
    pub wrong: f64,
    pub freed_bytes: f64,
    pub freed_mb: f64,
    pub freed_cpu: f64,
    pub ended: f64,
    pub paused: f64,
    pub removed: f64,
    pub spells: f64,
    pub peak_mb: Option<f64>,
    pub mean_cpu: Option<f64>,
    pub hot: Vec<Point>,
    pub hot_s: Vec<(i64, i64)>,
}

/// The after numbers of window `i` (`afterNumbers`).
pub fn after(log: &Log, i: usize, w: Win) -> After {
    let mem = spell_points(log, "memory", w);
    let cpu = spell_points(log, "cpu", w);
    let spans: Vec<(i64, i64)> = mem
        .iter()
        .chain(cpu.iter())
        .map(|p| (p.at, crate::cli::parse_iso(&p.end).unwrap_or(p.at)))
        .collect();
    let hours = covered_hours(log, i, w, &spans);
    let mut out = After {
        covered: hours > 0,
        hours,
        right: 0.0,
        wrong: 0.0,
        freed_bytes: 0.0,
        freed_mb: 0.0,
        freed_cpu: 0.0,
        ended: 0.0,
        paused: 0.0,
        removed: 0.0,
        spells: (mem.len() + cpu.len()) as f64,
        peak_mb: None,
        mean_cpu: None,
        hot: Vec::new(),
        hot_s: Vec::new(),
    };
    if !out.covered {
        return out;
    }
    let mut hot: Vec<Point> = mem.into_iter().chain(cpu).collect();
    hot.sort_by_key(|p| p.at);
    out.hot_s = hot
        .iter()
        .map(|p| (p.at, crate::cli::parse_iso(&p.end).unwrap_or(p.at)))
        .collect();
    out.hot = hot;
    let inside = |e: &Ev| e.t >= w.from && e.t < w.to;
    // A process the log says it ended more than once (same target) is one process, judged by its LAST end in the window.
    let mut last_end: HashMap<&str, usize> = HashMap::new();
    let (mut unnamed_ends, mut unnamed_won) = (0usize, 0usize);
    let (mut removes, mut won_removes) = (0usize, 0usize);
    for (n, e) in log.evs.iter().enumerate() {
        let K::Act(a) = &e.k else { continue };
        if !inside(e) || !a.done {
            continue;
        }
        match a.what {
            What::Remove => {
                removes += 1;
                if log.won[n] {
                    won_removes += 1;
                    out.freed_bytes += a.bytes.unwrap_or(0.0);
                }
            }
            What::End => match a.target.as_deref() {
                Some(t) => {
                    last_end.insert(t, n);
                }
                None => {
                    unnamed_ends += 1;
                    unnamed_won += usize::from(log.won[n]);
                    if log.won[n] {
                        out.freed_mb += a.mb.unwrap_or(0.0);
                        out.freed_cpu += a.cpu.unwrap_or(0.0);
                    }
                }
            },
            What::Pause => out.paused += 1.0,
            What::Other => {}
        }
    }
    let mut ended_won = unnamed_won;
    for &n in last_end.values() {
        let K::Act(a) = &log.evs[n].k else { continue };
        if log.won[n] {
            ended_won += 1;
            out.freed_mb += a.mb.unwrap_or(0.0);
            out.freed_cpu += a.cpu.unwrap_or(0.0);
        }
    }
    let ended = last_end.len() + unnamed_ends;
    let won_once = ended_won + won_removes;
    out.right = won_once as f64;
    out.wrong = (ended + removes - won_once) as f64;
    out.ended = ended as f64;
    out.removed = removes as f64;
    out.freed_cpu = js_round(out.freed_cpu * 10.0) / 10.0;
    // The engine that cleans reads its own lines: the Rust engine's, when it wrote any in the window.
    type SelfRow = (bool, Option<f64>, Option<f64>, Option<f64>);
    let selfs: Vec<SelfRow> = log
        .evs
        .iter()
        .filter(|e| inside(e))
        .filter_map(|e| match &e.k {
            K::SelfLine {
                rust,
                mem,
                rss,
                cpu,
            } => Some((*rust, *mem, *rss, *cpu)),
            _ => None,
        })
        .collect();
    let any_rust = selfs.iter().any(|s| s.0);
    let chosen: Vec<_> = selfs.iter().filter(|s| !any_rust || s.0).collect();
    let mems: Vec<f64> = chosen.iter().filter_map(|s| s.1).collect();
    let cpus: Vec<f64> = chosen.iter().filter_map(|s| s.3).collect();
    if !mems.is_empty() {
        out.peak_mb = mems.iter().cloned().reduce(f64::max);
        if !cpus.is_empty() {
            out.mean_cpu =
                Some(js_round(cpus.iter().sum::<f64>() / cpus.len() as f64 * 100.0) / 100.0);
        }
    }
    out
}

/// The joined length in seconds of the spells that touch the window, overlap counted once (`hotSeconds`).
pub fn hot_seconds(a: &After, w: Win) -> i64 {
    let mut spans: Vec<(i64, i64)> = a
        .hot
        .iter()
        .filter_map(|p| {
            Some((
                parse_iso(&p.start)?.max(w.from),
                parse_iso(&p.end)?.min(w.to),
            ))
        })
        .filter(|(s, e)| e > s)
        .collect();
    spans.sort_by_key(|s| s.0);
    let mut total = 0;
    let mut cur: Option<(i64, i64)> = None;
    for (s, e) in spans {
        match cur.as_mut() {
            Some(c) if s <= c.1 => c.1 = c.1.max(e),
            _ => {
                if let Some(c) = cur {
                    total += c.1 - c.0;
                }
                cur = Some((s, e));
            }
        }
    }
    if let Some(c) = cur {
        total += c.1 - c.0;
    }
    js_round(total as f64 / 1000.0) as i64
}

/// The share each value of the maker part `field` (0 company, 1 source in `Act.dims` order 1 and 3) made of the bytes won,
/// largest first; `None` when no space was won.
pub fn shares(log: &Log, w: Win, dim: usize) -> Option<Vec<(String, f64, f64)>> {
    let mut by: Vec<(String, f64)> = Vec::new();
    let mut total = 0.0;
    for (n, e) in log.evs.iter().enumerate() {
        let K::Act(a) = &e.k else { continue };
        if !(e.t >= w.from && e.t < w.to && log.won[n] && a.what == What::Remove) {
            continue;
        }
        let Some(b) = a.bytes.filter(|b| *b > 0.0) else {
            continue;
        };
        let name = a.dims[dim].clone().unwrap_or_else(|| "unknown".to_string());
        match by.iter_mut().find(|(k, _)| *k == name) {
            Some(x) => x.1 += b,
            None => by.push((name, b)),
        }
        total += b;
    }
    if total == 0.0 {
        return None;
    }
    by.sort_by(|x, y| {
        y.1.partial_cmp(&x.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| x.0.cmp(&y.0))
    });
    Some(
        by.into_iter()
            .map(|(n, b)| {
                let s = js_round(b / total * 1000.0) / 10.0;
                (n, b, s)
            })
            .collect(),
    )
}

/// `diskFullAt`: when the free space less all cleared since the start reaches zero, `(iso time, "reached" | "projected")`.
pub fn disk_full(points: &[(i64, f64, f64)]) -> Option<(i64, &'static str)> {
    let left: Vec<(i64, f64)> = points.iter().map(|p| (p.0, p.1 - p.2)).collect();
    if let Some(h) = left.iter().find(|p| p.1 <= 0.0) {
        return Some((h.0, "reached"));
    }
    if left.len() < 2 {
        return None;
    }
    let (first, last) = (left[0], left[left.len() - 1]);
    let slope = (last.1 - first.1) / (last.0 - first.0) as f64;
    if slope >= 0.0 || slope.is_nan() {
        return None;
    }
    Some(((last.0 as f64 + last.1 / -slope) as i64, "projected"))
}

/// The free-disk points and the cleared bytes of the window for `diskFull`, as `(time, free, cleared so far)`.
pub fn disk_points(log: &Log, w: Win) -> Vec<(i64, f64, f64)> {
    let mut cleared = 0.0;
    let mut pts = Vec::new();
    for (n, e) in log.evs.iter().enumerate() {
        if !(e.t >= w.from && e.t < w.to) {
            continue;
        }
        let won = match &e.k {
            K::Act(a) if log.won[n] && a.what == What::Remove => a.bytes.unwrap_or(0.0),
            _ => 0.0,
        };
        let free = match &e.k {
            K::Disk(b) => Some(*b),
            _ => None,
        };
        if free.is_none() && won == 0.0 {
            continue;
        }
        cleared += won;
        if let Some(f) = free {
            pts.push((e.t, f, cleared));
        }
    }
    pts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_respawn_name_is_the_name_in_brackets() {
        assert_eq!(respawn_name("123 (node server.js)"), "node server.js");
        assert_eq!(respawn_name("some folder"), "some folder");
        assert_eq!(respawn_name("12 name"), "12 name");
    }

    #[test]
    fn a_thing_that_came_back_within_a_day_is_not_won() {
        let dir = std::env::temp_dir().join(format!("sj-apilog-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let line = |at: &str, target: &str| {
            format!("{{\"at\":\"{at}\",\"act\":{{\"act\":\"remove\",\"subject\":\"folder\",\"target\":\"{target}\",\"rule\":\"worktrees\",\"done\":true,\"freedBytes\":100}}}}\n")
        };
        let text = format!(
            "{}{}{}",
            line("2026-12-30T01:00:00.000Z", "/a"),
            line("2026-12-30T02:00:00.000Z", "/a"),
            line("2026-12-30T02:30:00.000Z", "/b")
        );
        std::fs::write(dir.join("rust.log"), text).unwrap();
        let w = Win {
            from: parse_iso("2026-12-30T00:00:00.000Z").unwrap(),
            to: parse_iso("2026-12-31T00:00:00.000Z").unwrap(),
        };
        let log = read(&dir, &[w]);
        let a = after(&log, 0, w);
        assert!(a.covered);
        assert_eq!((a.right, a.wrong, a.freed_bytes), (2.0, 1.0, 200.0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
