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
const ACTS_MAX: usize = 20_000;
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

/// One act line, kept small: the strings are hashes or indexes into `Log::names`, so 20,000 acts take about 1.5 MB.
#[derive(Clone, Copy)]
pub struct Act {
    pub what: What,
    pub done: bool,
    /// The key of `cameBack`: the process (rule and name) or the folder.
    pub key: u64,
    /// The target of an ended process, `None` when the line names none (`a.target ?? a`).
    pub target: Option<u64>,
    /// The name of an ended process as `respawned` reads it.
    pub name: u64,
    pub bytes: f64,
    pub mb: f64,
    pub cpu: f32,
    /// Whether the line holds a finite `freedBytes`, `freedMb` and `freedCpuPct`.
    pub has: u8,
    /// Index in `Log::names` of the company and the source of the maker (0: none).
    pub company: u16,
    pub source: u16,
}

pub struct Spell {
    pub start: i64,
    pub end: i64,
}

pub enum K {
    Act(Act),
    Mem(Spell),
    Cpu(Spell),
    Disk(f64),
    Again(u64),
}

pub struct Ev {
    pub t: i64,
    pub k: K,
}

/// The `self` lines of one window, kept as sums: those of the Rust engine stand for the app when it wrote any.
#[derive(Clone, Default)]
pub struct SelfSum {
    /// Index 0: the lines of the Node engine, 1: those of the Rust engine.
    pub part: [SelfPart; 2],
}

/// A tally of numbers by value: the median of many readings with few distinct values, in memory of their count.
#[derive(Clone, Default)]
pub struct Tally(std::collections::HashMap<u64, usize>);

impl Tally {
    fn add(&mut self, x: f64) {
        *self.0.entry(x.to_bits()).or_insert(0) += 1;
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The median as `median` of src/after.mjs: the middle one, or the mean of the two middle ones to one decimal.
    fn median(&self) -> Option<f64> {
        let mut v: Vec<(f64, usize)> = self
            .0
            .iter()
            .map(|(b, n)| (f64::from_bits(*b), *n))
            .collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        let total: usize = v.iter().map(|x| x.1).sum();
        if total == 0 {
            return None;
        }
        let at = |k: usize| {
            let mut seen = 0;
            for (x, n) in &v {
                seen += n;
                if k < seen {
                    return *x;
                }
            }
            v[v.len() - 1].0
        };
        Some(if total % 2 == 1 {
            at((total - 1) / 2)
        } else {
            js_round((at(total / 2 - 1) + at(total / 2)) / 2.0 * 10.0) / 10.0
        })
    }
}

/// The numbers of the `self` lines of one engine in one window.
#[derive(Clone, Default)]
pub struct SelfPart {
    /// Lines with a memory number (`peakMb` or `rssMb`): the lines that make the app's memory known.
    pub mem_lines: usize,
    pub rss: Tally,
    pub cpu: Tally,
}

pub struct Log {
    pub evs: Vec<Ev>,
    /// For each window, the hours (counted from its start) in which a line of the log falls.
    pub hours: Vec<HashSet<i64>>,
    /// Whether an act line of an engine in `evs` is a winner (`wonLines`), by position in `evs`.
    pub won: Vec<bool>,
    pub selfs: Vec<SelfSum>,
    pub names: Vec<String>,
}

fn num(v: Option<&Json>) -> Option<f64> {
    v.and_then(Json::as_f64).filter(|n| n.is_finite())
}

fn hash(text: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn spell(v: &Json) -> Option<Spell> {
    Some(Spell {
        start: parse_iso(v.get("start")?.as_str()?)?,
        end: parse_iso(v.get("end")?.as_str()?)?,
    })
}

/// The time of a line without reading all of it: the first `"at":"` and the 24 characters after it.
fn quick_at(line: &str) -> Option<i64> {
    let i = line.find("\"at\":\"")? + 6;
    parse_iso(line.get(i..i + 24)?)
}

/// The text of a target as JavaScript's template would write it.
fn target_text(a: &Json) -> Option<String> {
    match a.get("target") {
        None | Some(Json::Null) => None,
        Some(Json::Str(s)) => Some(s.clone()),
        Some(other) => Some(other.render()),
    }
}

const NODE_KEYS: [&str; 5] = ["\"act\"", "Spell\"", "\"self\"", "\"disk\"", "\"relief\""];
const RUST_KEYS: [&str; 3] = ["\"act\"", "Spell\"", "\"self\""];
/// The most disk readings kept; past it every second one is dropped, so the first and the last are always there.
const DISK_MAX: usize = 12_000;

/// Reads each line of the log files that an answer needs and gives it to `f` as `(time, parsed line, from the Node log)`.
/// Every line of the Node log counts for the hours of the windows; of the Rust log only an act, spell or `self` line does
/// (`readEngineLog`). A line is read one at a time and none is kept.
fn scan(dir: &Path, wins: &[Win], hours: &mut [HashSet<i64>], f: &mut dyn FnMut(i64, &Json, bool)) {
    for (name, all) in [
        ("engine.log.1", true),
        ("engine.log", true),
        ("rust.log.1", false),
        ("rust.log", false),
    ] {
        let Ok(file) = std::fs::File::open(dir.join(name)) else {
            continue;
        };
        let mut r = std::io::BufReader::with_capacity(16 * 1024, file);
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
            let parsed = if keys.iter().any(|k| line.contains(k)) {
                match parse(line.trim()) {
                    Some(v @ Json::Obj(_)) => v
                        .get("at")
                        .and_then(Json::as_str)
                        .and_then(parse_iso)
                        .map(|t| (t, Some(v))),
                    _ => None,
                }
            } else if all {
                quick_at(&line).map(|t| (t, None))
            } else {
                None
            };
            let Some((t, v)) = parsed else { continue };
            // A line of the Rust log that holds none of the kept parts is not a line of the engine log.
            if !all
                && !v.as_ref().is_some_and(|v| {
                    ["act", "memorySpell", "cpuSpell", "self"]
                        .iter()
                        .any(|k| v.get(k).is_some_and(|x| !matches!(x, Json::Null)))
                })
            {
                continue;
            }
            for (i, w) in wins.iter().enumerate() {
                if t >= w.from && t < w.to {
                    hours[i].insert((t - w.from) / HOUR_MS);
                }
            }
            if let Some(v) = v {
                f(t, &v, all);
            }
        }
    }
}

fn what_of(a: &Json) -> What {
    match a.get("act").and_then(Json::as_str) {
        Some("remove") => What::Remove,
        Some("end") => What::End,
        Some("pause") => What::Pause,
        _ => What::Other,
    }
}

/// The engine log of `dir` as `readEngineLog` gives it, for the windows `wins`, kept as small records.
pub fn read(dir: &Path, wins: &[Win]) -> Log {
    let oldest = wins.iter().map(|w| w.from).min().unwrap_or(i64::MIN);
    let mut log = Log {
        evs: Vec::new(),
        hours: vec![HashSet::new(); wins.len()],
        won: Vec::new(),
        selfs: vec![SelfSum::default(); wins.len()],
        names: vec![String::new()],
    };
    let mut hours = std::mem::take(&mut log.hours);
    let mut evs: Vec<Ev> = Vec::with_capacity(ACTS_MAX.min(4096));
    let (mut skip_disk, mut disks, mut kept_disk) = (1usize, 0usize, 0usize);
    let mut from_rust = false;
    let mut names: HashMap<String, u16> = HashMap::new();
    let mut intern = |s: Option<&str>, table: &mut Vec<String>| -> u16 {
        let Some(s) = s.filter(|s| !s.is_empty()) else {
            return 0;
        };
        if let Some(i) = names.get(s) {
            return *i;
        }
        if table.len() >= u16::MAX as usize {
            return 0;
        }
        table.push(s.to_string());
        names.insert(s.to_string(), (table.len() - 1) as u16);
        (table.len() - 1) as u16
    };
    let mut table = std::mem::take(&mut log.names);
    let mut selfs = std::mem::take(&mut log.selfs);
    let mut acts = 0usize;
    scan(dir, wins, &mut hours, &mut |t, v, node| {
        if !node {
            from_rust = true;
        }
        if let Some(a) = v.get("act").filter(|a| a.is_object()) {
            // An act older than the oldest window is in no answer and can bring no other back.
            if t >= oldest && acts < ACTS_MAX {
                acts += 1;
                let what = what_of(a);
                let target = target_text(a);
                let rule = a.get("rule").and_then(Json::as_str).unwrap_or("");
                let process = a.get("subject").and_then(Json::as_str) == Some("process");
                let shown = target.as_deref().unwrap_or("undefined");
                let key = if process {
                    hash(&format!(
                        "process:{rule}:{}",
                        shown
                            .trim_start_matches(|c: char| c.is_ascii_digit())
                            .trim_start()
                    ))
                } else {
                    hash(&format!("folder:{shown}"))
                };
                let maker = a.get("maker");
                let part = |k: &str| {
                    maker
                        .and_then(|m| m.get(k))
                        .and_then(Json::as_str)
                        .map(str::to_string)
                };
                let (company, source) = (part("company"), part("source"));
                let (bytes, mb, cpu) = (
                    num(a.get("freedBytes")),
                    num(a.get("freedMb")),
                    num(a.get("freedCpuPct")),
                );
                evs.push(Ev {
                    t,
                    k: K::Act(Act {
                        what,
                        done: a.get("done").and_then(Json::as_bool) == Some(true),
                        key,
                        target: target.as_deref().map(hash),
                        name: hash(respawn_name(shown)),
                        bytes: bytes.unwrap_or(0.0),
                        mb: mb.unwrap_or(0.0),
                        cpu: cpu.unwrap_or(0.0) as f32,
                        has: u8::from(bytes.is_some())
                            | u8::from(mb.is_some()) << 1
                            | u8::from(cpu.is_some()) << 2,
                        company: intern(company.as_deref(), &mut table),
                        source: intern(source.as_deref(), &mut table),
                    }),
                });
            }
        }
        if let Some(s) = v.get("memorySpell").and_then(spell) {
            evs.push(Ev { t, k: K::Mem(s) });
        }
        if let Some(s) = v.get("cpuSpell").and_then(spell) {
            evs.push(Ev { t, k: K::Cpu(s) });
        }
        if let Some(s) = v.get("self").filter(|s| s.is_object()) {
            let rust = v.get("engine").and_then(Json::as_str) == Some("rust");
            for (i, w) in wins.iter().enumerate() {
                if t < w.from || t >= w.to {
                    continue;
                }
                let part = &mut selfs[i].part[usize::from(rust)];
                if num(s.get("peakMb"))
                    .or_else(|| num(s.get("rssMb")))
                    .is_some()
                {
                    part.mem_lines += 1;
                }
                if let Some(m) = num(s.get("rssMb")) {
                    part.rss.add(m);
                }
                if let Some(c) = num(s.get("cpuPct")) {
                    part.cpu.add(c);
                }
            }
        }
        if !node {
            return;
        }
        if let Some(b) = num(v.get("disk").and_then(|d| d.get("lowestBytes"))) {
            disks += 1;
            if disks % skip_disk == 0 {
                evs.push(Ev { t, k: K::Disk(b) });
                kept_disk += 1;
                if kept_disk > DISK_MAX {
                    // Too many readings: keep every second one, and from now on every second of those that come.
                    skip_disk *= 2;
                    let mut n = 0usize;
                    evs.retain(|e| match e.k {
                        K::Disk(_) => {
                            n += 1;
                            n % 2 == 1
                        }
                        _ => true,
                    });
                    kept_disk = n.div_ceil(2);
                }
            }
        }
        if v.get("relief").and_then(Json::as_str) == Some("respawning") {
            if let Some(n) = v.get("name").and_then(Json::as_str) {
                evs.push(Ev {
                    t,
                    k: K::Again(hash(&crate::names::label_here(n))),
                });
            }
        }
    });
    let _ = from_rust;
    log.hours = hours;
    log.names = table;
    log.selfs = selfs;
    // Both engines' lines, oldest first; the order of the files breaks a tie.
    evs.sort_by_key(|e| e.t);
    log.won = won_flags(&evs);
    log.evs = evs;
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

/// For each event, whether it is an act line that won something (`wonLines`): done, not a thing that came back within
/// a day, and not an ended process that respawned within ten minutes.
fn won_flags(evs: &[Ev]) -> Vec<bool> {
    let mut idx: Vec<usize> = (0..evs.len())
        .filter(|&i| matches!(&evs[i].k, K::Act(a) if a.done && matches!(a.what, What::Remove | What::End)))
        .collect();
    idx.sort_by_key(|&i| evs[i].t);
    let mut back = HashSet::new();
    let mut next: HashMap<u64, i64> = HashMap::new();
    for &i in idx.iter().rev() {
        let K::Act(a) = &evs[i].k else { continue };
        if let Some(&later) = next.get(&a.key) {
            if later - evs[i].t <= DAY_MS {
                back.insert(i);
            }
        }
        next.insert(a.key, evs[i].t);
    }
    let backs: Vec<(u64, i64)> = evs
        .iter()
        .filter_map(|e| match &e.k {
            K::Again(n) => Some((*n, e.t)),
            _ => None,
        })
        .collect();
    evs.iter()
        .enumerate()
        .map(|(i, e)| match &e.k {
            K::Act(a) if a.done && !back.contains(&i) => {
                if a.what == What::End {
                    !backs
                        .iter()
                        .any(|(n, t)| *n == a.name && *t >= e.t && *t - e.t <= BACK_MS)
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
    pub start: i64,
    pub end: i64,
    pub seconds: i64,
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
            start: p.start,
            end: p.end,
            seconds: js_round((p.end.min(w.to) - p.start.max(w.from)) as f64 / 1000.0) as i64,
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
    pub median_mb: Option<f64>,
    pub median_cpu: Option<f64>,
    pub hot: Vec<Point>,
}

/// The after numbers of window `i` (`afterNumbers`).
pub fn after(log: &Log, i: usize, w: Win) -> After {
    let mem = spell_points(log, "memory", w);
    let cpu = spell_points(log, "cpu", w);
    let spans: Vec<(i64, i64)> = mem
        .iter()
        .chain(cpu.iter())
        .map(|p| (p.start, p.end))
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
        median_mb: None,
        median_cpu: None,
        hot: Vec::new(),
    };
    if !out.covered {
        return out;
    }
    let mut hot: Vec<Point> = mem.into_iter().chain(cpu).collect();
    hot.sort_by_key(|p| p.start);
    out.hot = hot;
    let inside = |e: &Ev| e.t >= w.from && e.t < w.to;
    // A process the log says it ended more than once (same target) is one process, judged by its LAST end in the window.
    let mut last_end: HashMap<u64, usize> = HashMap::new();
    let (mut unnamed_ends, mut unnamed_won) = (0usize, 0usize);
    let (mut removes, mut won_removes) = (0usize, 0usize);
    let ends_won = |a: &Act, out: &mut After| {
        out.freed_mb += if a.has & 2 != 0 { a.mb } else { 0.0 };
        out.freed_cpu += if a.has & 4 != 0 {
            f64::from(a.cpu)
        } else {
            0.0
        };
    };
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
                    out.freed_bytes += if a.has & 1 != 0 { a.bytes } else { 0.0 };
                }
            }
            What::End => match a.target {
                Some(t) => {
                    last_end.insert(t, n);
                }
                None => {
                    unnamed_ends += 1;
                    if log.won[n] {
                        unnamed_won += 1;
                        ends_won(a, &mut out);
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
            ends_won(a, &mut out);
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
    let s = &log.selfs[i];
    let part = if s.part[1].mem_lines > 0 || !s.part[1].cpu.is_empty() {
        &s.part[1]
    } else {
        &s.part[0]
    };
    // The median of the self lines in the window, as the Node scorecard gives it (medianMb, medianCpuPct).
    if part.mem_lines > 0 {
        out.median_mb = part.rss.median();
        out.median_cpu = part.cpu.median().map(|c| js_round(c * 100.0) / 100.0);
    }
    out
}

/// The joined length in seconds of the spells that touch the window, overlap counted once (`hotSeconds`).
pub fn hot_seconds(a: &After, w: Win) -> i64 {
    let mut spans: Vec<(i64, i64)> = a
        .hot
        .iter()
        .map(|p| (p.start.max(w.from), p.end.min(w.to)))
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

/// The share each company (`company` true) or source made of the bytes won, largest first; `None` when no space was won.
pub fn shares(log: &Log, w: Win, company: bool) -> Option<Vec<(String, f64, f64)>> {
    let mut by: Vec<(String, f64)> = Vec::new();
    let mut total = 0.0;
    for (n, e) in log.evs.iter().enumerate() {
        let K::Act(a) = &e.k else { continue };
        if !(e.t >= w.from && e.t < w.to && log.won[n] && a.what == What::Remove) {
            continue;
        }
        if a.has & 1 == 0 || a.bytes <= 0.0 {
            continue;
        }
        let i = usize::from(if company { a.company } else { a.source });
        let name = if i == 0 {
            "unknown".to_string()
        } else {
            log.names[i].clone()
        };
        match by.iter_mut().find(|(k, _)| *k == name) {
            Some(x) => x.1 += a.bytes,
            None => by.push((name, a.bytes)),
        }
        total += a.bytes;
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

/// `diskFullAt`: when the free space less all cleared since the start reaches zero, `(time, "reached" | "projected")`.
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
            K::Act(a) if log.won[n] && a.what == What::Remove && a.has & 1 != 0 => a.bytes,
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

/// The things done and stepped in over the periods that end at `now`, from the act lines (`counts` of the API): for each
/// `(from)` of `froms`, `(cleared, stepped in)`. An ended process counts once for a period however often the log says it ended.
pub fn count_acts(dir: &Path, froms: &[i64], now: i64) -> Vec<(f64, f64)> {
    let mut out = vec![(0.0, 0.0); froms.len()];
    let mut ended: HashSet<(usize, u64)> = HashSet::new();
    scan(dir, &[], &mut [], &mut |t, v, _| {
        let Some(a) = v.get("act").filter(|a| a.is_object()) else {
            return;
        };
        if a.get("done").and_then(Json::as_bool) != Some(true) {
            return;
        }
        let what = what_of(a);
        let clears = matches!(what, What::Remove | What::End);
        if !clears && what != What::Pause {
            return;
        }
        let target = hash(&target_text(a).unwrap_or_else(|| "undefined".to_string()));
        for (i, from) in froms.iter().enumerate() {
            if t < *from || t > now {
                continue;
            }
            if what == What::End && !ended.insert((i, target)) {
                continue;
            }
            if clears {
                out[i].0 += 1.0;
            }
            out[i].1 += 1.0;
        }
    });
    out
}

/// One line of the cleared list: the hour, the maker parts (app, company, type, source, agent, session), the rule and the
/// count, bytes and memory of the acts of that hour.
pub type Line = (i64, [u16; 7], f64, f64, f64);

/// The acts of the hours `from..=to` (hours since the epoch) added up by hour and maker, and the last free-disk reading of each hour.
pub fn cleared_lines(
    dir: &Path,
    from: i64,
    to: i64,
    keep: &dyn Fn(i64) -> bool,
) -> (Vec<String>, Vec<Line>, Vec<(i64, f64)>) {
    let mut names: Vec<String> = Vec::new();
    let mut index: HashMap<String, u16> = HashMap::new();
    let mut lines: Vec<Line> = Vec::new();
    let mut disk: HashMap<i64, (i64, f64)> = HashMap::new();
    scan(dir, &[], &mut [], &mut |t, v, node| {
        let hour = t.div_euclid(HOUR_MS);
        if hour < from || hour > to || !keep(hour) {
            return;
        }
        if let Some(a) = v.get("act").filter(|a| a.is_object()) {
            if a.get("done").and_then(Json::as_bool) == Some(true) {
                let maker = a.get("maker");
                let mut intern = |s: &str| -> u16 {
                    if let Some(i) = index.get(s) {
                        return *i;
                    }
                    let i = names.len().min(u16::MAX as usize) as u16;
                    names.push(s.to_string());
                    index.insert(s.to_string(), i);
                    i
                };
                let mut dim = |k: &str| {
                    let v = maker
                        .and_then(|m| m.get(k))
                        .and_then(Json::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("unknown");
                    intern(v)
                };
                let key = [
                    dim("app"),
                    dim("company"),
                    dim("type"),
                    dim("source"),
                    dim("agent"),
                    dim("session"),
                    0,
                ];
                let rule = a
                    .get("rule")
                    .and_then(Json::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("unknown");
                let mut key = key;
                key[6] = intern(rule);
                let i = match lines.iter().position(|r| r.0 == hour && r.1 == key) {
                    Some(i) => i,
                    None => {
                        lines.push((hour, key, 0.0, 0.0, 0.0));
                        lines.len() - 1
                    }
                };
                lines[i].2 += 1.0;
                lines[i].3 += num(a.get("freedBytes")).filter(|b| *b > 0.0).unwrap_or(0.0);
                lines[i].4 += num(a.get("freedMb")).filter(|b| *b > 0.0).unwrap_or(0.0);
            }
        }
        if node {
            if let Some(b) =
                num(v.get("disk").and_then(|d| d.get("lowestBytes"))).filter(|b| *b > 0.0)
            {
                let e = disk.entry(hour).or_insert((t, b));
                if t >= e.0 {
                    *e = (t, b);
                }
            }
        }
    });
    let mut points: Vec<(i64, f64)> = disk.into_iter().map(|(h, (_, b))| (h, b)).collect();
    points.sort_by_key(|p| p.0);
    (names, lines, points)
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
