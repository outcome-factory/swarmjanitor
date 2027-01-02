//! Two hourly checks of `results.jsonl`, ported from Node with the same lines:
//!
//! - `help` (`src/help-check.mjs`, `src/help.mjs`, `src/after.mjs`): the five numbers of the "how much it helped"
//!   panel are worked out twice over one window, once with plain sums over `engine.log` and once the way the panel
//!   does (`engine.log` with the act, spell and `self` lines of `rust.log`), and compared. It adds one
//!   `{"at","check":"help","case","ok"}` line for each case, and nothing when a `help` line of the current hour is
//!   in the file already.
//! - `finds-finished` (`ops/finds-finished.mjs`, `src/finds-finished-job.mjs`): planted pairs (one finished item, one
//!   to keep) are counted as cleared or missed, and one `{"at","check":"finds-finished","engine","cleared","missed"}`
//!   line (with `"fault":true` when a kept item was lost) is added. A scheduled run holds a lock with its start time;
//!   a run that finds a fresh lock is skipped, and a run that fails or goes over its time cap adds no line.
//!
//! Every line goes through `fullpass::append_line`. Numbers follow JavaScript: times are `f64` milliseconds and a
//! time that cannot be read is NaN, so it fails every comparison as it does in Node.

use crate::cli::parse_iso;
use crate::fullpass::append_line;
use crate::json::{self, Json};
use crate::log::{iso, json_string};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 3_600_000;
const DAY_MS: f64 = 86_400_000.0;
/// An ended process seen again this soon won nothing (relief's respawn time).
const BACK_MS: f64 = 600_000.0;

/// The five cases of the help check, in the order they are written.
pub const HELP_CASES: [&str; 5] = [
    "space",
    "disk-full-date",
    "memory",
    "hot-time",
    "maker-share",
];

/// The window of a name: `6h`, `1d`, `1w` or `1mo`.
pub fn window_ms(name: &str) -> Option<i64> {
    match name {
        "6h" => Some(6 * HOUR),
        "1d" => Some(24 * HOUR),
        "1w" => Some(7 * 24 * HOUR),
        "1mo" => Some(30 * 24 * HOUR),
        _ => None,
    }
}

/// One value of a case: a number or a text (a date, or the makers as JSON text). `None` is an empty case.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Num(f64),
    Text(String),
}

/// The value of each case, in the order of `HELP_CASES`.
pub type Values = [Option<Val>; 5];

// ---- JavaScript rules ----

/// `Math.round`: the nearest whole number, a half going up.
pub fn js_round(x: f64) -> f64 {
    let r = x.floor();
    if x - r >= 0.5 {
        r + 1.0
    } else {
        r
    }
}

fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

/// A number as `String(n)` writes it, for whole numbers and the common short decimals.
pub fn js_num(n: f64) -> String {
    if n.is_nan() {
        "NaN".into()
    } else if n.is_infinite() {
        if n > 0.0 { "Infinity" } else { "-Infinity" }.into()
    } else if n == 0.0 {
        "0".into()
    } else if n.fract() == 0.0 && n.abs() < 1e21 {
        format!("{n:.0}")
    } else {
        format!("{n}")
    }
}

/// Whether a value is true in JavaScript (a missing value is false).
fn truthy(v: Option<&Json>) -> bool {
    match v {
        None | Some(Json::Null) => false,
        Some(Json::Bool(b)) => *b,
        Some(Json::Num(n)) => *n != 0.0 && !n.is_nan(),
        Some(Json::Str(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `String(v)` of a value (a missing value is `undefined`).
fn js_string(v: Option<&Json>) -> String {
    match v {
        None => "undefined".into(),
        Some(Json::Null) => "null".into(),
        Some(Json::Bool(b)) => b.to_string(),
        Some(Json::Num(n)) => js_num(*n),
        Some(Json::Str(s)) => s.clone(),
        Some(Json::Arr(a)) => a
            .iter()
            .map(|x| match x {
                Json::Null => String::new(),
                x => js_string(Some(x)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Json::Obj(_)) => "[object Object]".into(),
    }
}

/// `Number(text)` of a lock file: empty is 0, text that is no number is NaN.
pub fn js_number(text: &str) -> f64 {
    let t = text.trim();
    if t.is_empty() {
        return 0.0;
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    for (p, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ] {
        if let Some(rest) = t.strip_prefix(p) {
            return u64::from_str_radix(rest, radix).map_or(f64::NAN, |v| v as f64);
        }
    }
    if t.chars()
        .any(|c| c.is_ascii_alphabetic() && c != 'e' && c != 'E')
    {
        return f64::NAN;
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

/// A number that `Number.isFinite` accepts.
fn finite(v: Option<&Json>) -> Option<f64> {
    match v {
        Some(Json::Num(n)) if n.is_finite() => Some(*n),
        _ => None,
    }
}

fn str_is(v: Option<&Json>, s: &str) -> bool {
    v.and_then(Json::as_str) == Some(s)
}

/// `Date.parse` of a time text: NaN for anything that is not an ISO UTC time.
fn parse_time(v: Option<&Json>) -> f64 {
    v.and_then(Json::as_str)
        .and_then(parse_iso)
        .map_or(f64::NAN, |t| t as f64)
}

fn time_of(l: &Json) -> f64 {
    parse_time(l.get("at"))
}

/// `new Date(ms).toISOString()`; `None` where JavaScript has no such date.
fn iso_of(ms: f64) -> Option<String> {
    (ms.is_finite() && ms.abs() <= 8.64e15).then(|| iso(ms.trunc() as i64))
}

/// `s.replace(/^\d+\s*/, "")`: a leading process id goes.
fn strip_pid(s: &str) -> &str {
    let digits = s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 {
        return s;
    }
    s[digits..].trim_start()
}

/// `s.replace(/^\d+\s*\((.*)\)$/, "$1")`: `123 (name)` gives `name`; anything else stays.
fn paren_name(s: &str) -> &str {
    let rest = strip_pid(s);
    if rest.len() == s.len() {
        return s;
    }
    match rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        Some(inner) if !inner.contains(['\n', '\r', '\u{2028}', '\u{2029}']) => inner,
        _ => s,
    }
}

/// The key `keyOf` gives an act: a process by its rule and name without the pid, a folder by its path.
fn key_of(a: &Json) -> String {
    if str_is(a.get("subject"), "process") {
        format!(
            "process:{}:{}",
            js_string(a.get("rule")),
            strip_pid(&js_string(a.get("target")))
        )
    } else {
        format!("folder:{}", js_string(a.get("target")))
    }
}

/// A `Map` key of a value: equal for equal strings, numbers and flags, distinct for each object (`own`).
fn map_key(v: Option<&Json>, own: usize) -> String {
    match v {
        None => "u".into(),
        Some(Json::Null) => "null".into(),
        Some(Json::Bool(b)) => format!("b:{b}"),
        Some(Json::Num(n)) => format!("n:{}", js_num(*n)),
        Some(Json::Str(s)) => format!("s:{s}"),
        Some(_) => format!("o:{own}"),
    }
}

fn act_of(l: &Json) -> Option<&Json> {
    l.get("act")
}

fn act_done(l: &Json) -> bool {
    truthy(act_of(l).and_then(|a| a.get("done")))
}

fn act_is(l: &Json, kind: &str) -> bool {
    str_is(act_of(l).and_then(|a| a.get("act")), kind)
}

fn freed_bytes(l: &Json) -> Option<f64> {
    finite(act_of(l).and_then(|a| a.get("freedBytes")))
}

fn sort_by_time(v: &mut [usize], t: &[f64]) {
    v.sort_by(|a, b| {
        t[*a]
            .partial_cmp(&t[*b])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

// ---- reading the logs ----

fn with_one(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(".1");
    PathBuf::from(s)
}

/// The JSON objects of a log and its one older copy (`<file>.1`), oldest first; a line that is not an object is
/// left out, and a file that cannot be read is empty.
pub fn read_log(path: &Path) -> Vec<Json> {
    let mut out = Vec::new();
    for p in [with_one(path), path.to_path_buf()] {
        let Ok(text) = std::fs::read_to_string(&p) else {
            continue;
        };
        for l in text.split('\n').filter(|l| !l.is_empty()) {
            if let Some(v @ Json::Obj(_)) = json::parse(l) {
                out.push(v);
            }
        }
    }
    out
}

/// The lines the panel reads (`readEngineLog`): `engine.log`, and the act, spell and `self` lines of `rust.log`,
/// all sorted by time (a time that cannot be read counts as 0), the file order kept for equal times.
pub fn panel_log(dir: &Path) -> Vec<Json> {
    let node = read_log(&dir.join("engine.log"));
    let acts: Vec<Json> = read_log(&dir.join("rust.log"))
        .into_iter()
        .filter(|l| {
            ["act", "memorySpell", "cpuSpell", "self"]
                .iter()
                .any(|k| truthy(l.get(k)))
        })
        .collect();
    if acts.is_empty() {
        return node;
    }
    let mut all: Vec<(f64, Json)> = node
        .into_iter()
        .chain(acts)
        .map(|l| {
            let t = time_of(&l);
            (if t.is_nan() { 0.0 } else { t }, l)
        })
        .collect();
    all.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    all.into_iter().map(|(_, l)| l).collect()
}

/// The lines the plain sums read (`bothLogs`): `engine.log` and the act, spell and `self` lines of `rust.log`, an act
/// that both hold counted once, sorted by time with the order kept for equal times.
fn plain_log(dir: &Path) -> Vec<Json> {
    let is_act = |l: &Json| matches!(l.get("act"), Some(Json::Obj(_)));
    let node = read_log(&dir.join("engine.log"));
    let light = read_log(&dir.join("rust.log")).into_iter().filter(|l| {
        ["act", "memorySpell", "cpuSpell", "self"]
            .iter()
            .any(|k| truthy(l.get(k)))
    });
    let (mut node_acts, mut rest) = (Vec::new(), Vec::new());
    for l in node {
        if is_act(&l) {
            node_acts.push(l);
        } else {
            rest.push(l);
        }
    }
    let mut light_acts = Vec::new();
    for l in light {
        if is_act(&l) {
            light_acts.push(l);
        } else {
            rest.push(l);
        }
    }
    rest.extend(crate::chk_totals::merge_acts(vec![node_acts, light_acts]));
    let mut all: Vec<(f64, Json)> = rest
        .into_iter()
        .map(|l| {
            let t = time_of(&l);
            (if t.is_nan() { 0.0 } else { t }, l)
        })
        .collect();
    all.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    all.into_iter().map(|(_, l)| l).collect()
}

// ---- the panel's numbers (src/help.mjs over src/after.mjs) ----

#[derive(Clone, Copy)]
struct Spell {
    s: f64,
    e: f64,
}

/// The spells of `kind` that touch [from, to), oldest first; of two spells whose start and end are each within 2
/// seconds, one (both engines saw it).
fn spell_points(lines: &[Json], kind: &str, from: f64, to: f64) -> Vec<Spell> {
    let mut ps = raw_spells(lines, kind, from, to);
    ps.sort_by(|a, b| a.s.partial_cmp(&b.s).unwrap_or(std::cmp::Ordering::Equal));
    let mut kept: Vec<Spell> = Vec::new();
    for p in ps {
        let twin = kept
            .iter()
            .rev()
            .take_while(|k| k.s >= p.s - 2000.0)
            .any(|k| (k.e - p.e).abs() <= 2000.0);
        if !twin {
            kept.push(p);
        }
    }
    kept
}

/// Every spell of `kind` that touches [from, to), as the logs hold it, twins kept (the plain sum reads them all).
fn raw_spells(lines: &[Json], kind: &str, from: f64, to: f64) -> Vec<Spell> {
    let key = format!("{kind}Spell");
    lines
        .iter()
        .filter_map(|l| l.get(&key).filter(|s| truthy(Some(s))))
        .map(|s| Spell {
            s: parse_time(s.get("start")),
            e: parse_time(s.get("end")),
        })
        .filter(|p| p.s.is_finite() && p.e.is_finite() && p.s < to && p.e >= from)
        .collect()
}

/// The hours of [from, to) that hold a line or that a spell spans.
fn covered_hours(times: &[f64], from: f64, to: f64, spells: &[Spell]) -> usize {
    let h = HOUR as f64;
    let mut hours: HashSet<i64> = times
        .iter()
        .filter(|t| **t >= from && **t < to)
        .map(|t| ((t - from) / h).floor() as i64)
        .collect();
    for s in spells {
        let last = ((js_min(s.e, to - 1.0) - from) / h).floor() as i64;
        let mut i = ((js_max(s.s, from) - from) / h).floor() as i64;
        while i <= last {
            hours.insert(i);
            i += 1;
        }
    }
    hours.len()
}

/// The done remove and end lines whose thing came back within a day (`cameBack` of src/after.mjs).
fn came_back_panel(lines: &[Json], times: &[f64]) -> HashSet<usize> {
    let mut acts: Vec<usize> = (0..lines.len())
        .filter(|&i| {
            let l = &lines[i];
            act_done(l) && (act_is(l, "remove") || act_is(l, "end")) && times[i].is_finite()
        })
        .collect();
    sort_by_time(&mut acts, times);
    let mut next: HashMap<String, f64> = HashMap::new();
    let mut back = HashSet::new();
    for &i in acts.iter().rev() {
        let key = act_of(&lines[i]).map(key_of).unwrap_or_default();
        if let Some(later) = next.get(&key) {
            if later - times[i] <= DAY_MS {
                back.insert(i);
            }
        }
        next.insert(key, times[i]);
    }
    back
}

/// The lines of `inside` that won something (`wonLines`): done, not back within a day, and not an ended process that
/// respawned within ten minutes.
fn won_panel(lines: &[Json], times: &[f64], inside: &[usize]) -> Vec<usize> {
    let back = came_back_panel(lines, times);
    let backs: Vec<(String, f64)> = lines
        .iter()
        .zip(times)
        .filter(|(l, _)| str_is(l.get("relief"), "respawning"))
        .filter_map(|(l, t)| Some((crate::names::label_here(l.get("name")?.as_str()?), *t)))
        .collect();
    let respawned = |i: usize| {
        let target = js_string(act_of(&lines[i]).and_then(|a| a.get("target")));
        let name = paren_name(&target);
        let t = times[i];
        backs
            .iter()
            .any(|(n, b)| n == name && *b >= t && *b - t <= BACK_MS)
    };
    inside
        .iter()
        .copied()
        .filter(|&i| {
            let l = &lines[i];
            act_done(l) && !back.contains(&i) && !(act_is(l, "end") && respawned(i))
        })
        .collect()
}

/// The share each value of `field` made of the bytes of the removals in `won`, largest first.
fn shares(lines: &[Json], won: &[usize], field: &str) -> Option<String> {
    let mut by: Vec<(String, f64)> = Vec::new();
    let mut total = 0.0;
    for &i in won {
        let l = &lines[i];
        let Some(b) = freed_bytes(l).filter(|b| act_is(l, "remove") && *b > 0.0) else {
            continue;
        };
        add_share(&mut by, maker_name(l, field), b);
        total += b;
    }
    if total == 0.0 {
        return None;
    }
    Some(render_shares(by, total))
}

fn maker_name(l: &Json, field: &str) -> String {
    match act_of(l)
        .and_then(|a| a.get("maker"))
        .and_then(|m| m.get(field))
    {
        Some(Json::Str(s)) if !s.is_empty() => s.clone(),
        _ => crate::makers::UNKNOWN.to_string(),
    }
}

fn add_share(by: &mut Vec<(String, f64)>, name: String, bytes: f64) {
    match by.iter_mut().find(|(n, _)| *n == name) {
        Some(e) => e.1 += bytes,
        None => by.push((name, bytes)),
    }
}

/// `[{name, bytes, share}]` largest first, as JSON text.
fn render_shares(mut by: Vec<(String, f64)>, total: f64) -> String {
    by.sort_by(|x, y| {
        y.1.partial_cmp(&x.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| x.0.cmp(&y.0))
    });
    let mut out = String::from("[");
    for (i, (name, bytes)) in by.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"name\":");
        json_string(name, &mut out);
        out.push_str(&format!(
            ",\"bytes\":{},\"share\":{}}}",
            js_num(*bytes),
            js_num(js_round(bytes / total * 1000.0) / 10.0)
        ));
    }
    out.push(']');
    out
}

/// When the disk would have been full (`diskFullAt`): points are `(time, free less cleared)`, oldest first. The first
/// point at or below 0 ("reached"), else the line through the first and last followed to 0 ("projected").
pub fn disk_full_at(points: &[(f64, f64)]) -> (Option<String>, Option<&'static str>) {
    if let Some(hit) = points.iter().find(|p| p.1 <= 0.0) {
        return (iso_of(hit.0), Some("reached"));
    }
    if points.len() < 2 {
        return (None, None);
    }
    let (t0, v0) = points[0];
    let (t1, v1) = points[points.len() - 1];
    let slope = (v1 - v0) / (t1 - t0);
    // `!(slope < 0)` in Node: a NaN slope gives no date either.
    if slope.partial_cmp(&0.0) != Some(std::cmp::Ordering::Less) {
        return (None, None);
    }
    (iso_of(t1 + v1 / -slope), Some("projected"))
}

/// The five values the panel shows for [from, to) (`caseValues(helpNumbers(..))`); all empty when the log does
/// not reach into the window.
pub fn panel_values(lines: &[Json], from: f64, to: f64) -> Values {
    let times: Vec<f64> = lines.iter().map(time_of).collect();
    let mem = spell_points(lines, "memory", from, to);
    let cpu = spell_points(lines, "cpu", from, to);
    let spells: Vec<Spell> = mem.iter().chain(&cpu).copied().collect();
    if covered_hours(&times, from, to, &spells) == 0 {
        return Default::default();
    }
    let inside: Vec<usize> = (0..lines.len())
        .filter(|&i| times[i] >= from && times[i] < to)
        .collect();
    let won = won_panel(lines, &times, &inside);
    let won_set: HashSet<usize> = won.iter().copied().collect();

    // Space: the removals that won.
    let space: f64 = won
        .iter()
        .filter(|&&i| act_is(&lines[i], "remove"))
        .map(|&i| freed_bytes(&lines[i]).unwrap_or(0.0))
        .sum();

    // Memory: each process by its last end in the window, counted when that end won.
    let mut last_end: Vec<(String, usize)> = Vec::new();
    for &i in &inside {
        if !(act_done(&lines[i]) && act_is(&lines[i], "end")) {
            continue;
        }
        let key = match act_of(&lines[i]).and_then(|a| a.get("target")) {
            None | Some(Json::Null) => format!("o:{i}"),
            t => map_key(t, i),
        };
        match last_end.iter_mut().find(|(k, _)| *k == key) {
            Some(e) => e.1 = i,
            None => last_end.push((key, i)),
        }
    }
    let memory: f64 = last_end
        .iter()
        .filter(|(_, i)| won_set.contains(i))
        .map(|(_, i)| finite(act_of(&lines[*i]).and_then(|a| a.get("freedMb"))).unwrap_or(0.0))
        .sum();

    // Hot time: the spells cut to the window, joined where they overlap.
    // Every spell of both logs, twins too: a twin that ends a little later adds its seconds, as the plain sum does.
    let every: Vec<Spell> = raw_spells(lines, "memory", from, to)
        .into_iter()
        .chain(raw_spells(lines, "cpu", from, to))
        .collect();
    let mut spans: Vec<(f64, f64)> = every
        .iter()
        .map(|p| (js_max(p.s, from), js_min(p.e, to)))
        .filter(|(s, e)| e > s)
        .collect();
    spans.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let hot = js_round(joined_ms(&spans) / 1000.0);

    // Disk: free space at each reading less what was cleared up to then.
    let mut events: Vec<(f64, Option<f64>, f64)> = inside
        .iter()
        .map(|&i| {
            let l = &lines[i];
            let free = finite(l.get("disk").and_then(|d| d.get("lowestBytes")));
            let won = if won_set.contains(&i) && act_is(l, "remove") {
                freed_bytes(l).unwrap_or(0.0)
            } else {
                0.0
            };
            (times[i], free, won)
        })
        .filter(|(t, free, won)| t.is_finite() && (free.is_some() || *won != 0.0))
        .collect();
    events.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut cleared = 0.0;
    let mut points = Vec::new();
    for (t, free, won) in events {
        cleared += won;
        if let Some(f) = free {
            points.push((t, f - cleared));
        }
    }
    let disk = if points.is_empty() {
        None
    } else {
        disk_full_at(&points).0
    };

    let makers = match (
        shares(lines, &won, "company"),
        shares(lines, &won, "source"),
    ) {
        (Some(c), Some(s)) => Some(Val::Text(format!("[{c},{s}]"))),
        _ => None,
    };
    [
        (space > 0.0).then_some(Val::Num(space)),
        disk.map(Val::Text),
        (memory > 0.0).then_some(Val::Num(memory)),
        (hot > 0.0).then_some(Val::Num(hot)),
        makers,
    ]
}

fn joined_ms(spans: &[(f64, f64)]) -> f64 {
    let mut total = 0.0;
    let mut open: Option<(f64, f64)> = None;
    for &(a, b) in spans {
        match open.as_mut() {
            Some(o) if a <= o.1 => o.1 = o.1.max(b),
            _ => {
                if let Some(o) = open {
                    total += o.1 - o.0;
                }
                open = Some((a, b));
            }
        }
    }
    if let Some(o) = open {
        total += o.1 - o.0;
    }
    total
}

// ---- the plain sums (src/help-check.mjs, plainNumbers) ----

/// The five values worked out again with plain sums from the raw lines of `engine.log` (and `engine.log.1`) over
/// [from, to); all empty when no line is inside the window.
pub fn plain_values(lines: &[Json], from: f64, to: f64) -> Values {
    let times: Vec<f64> = lines.iter().map(time_of).collect();
    let inside: Vec<usize> = (0..lines.len())
        .filter(|&i| times[i] >= from && times[i] < to)
        .collect();
    if inside.is_empty() {
        return Default::default();
    }
    // The done lines of each kind of act and key, oldest first.
    let mut done: Vec<usize> = (0..lines.len()).filter(|&i| act_done(&lines[i])).collect();
    sort_by_time(&mut done, &times);
    let group_of = |i: usize| {
        let a = act_of(&lines[i]);
        format!(
            "{}|{}",
            js_string(a.and_then(|a| a.get("act"))),
            a.map(key_of).unwrap_or_default()
        )
    };
    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    for &i in &done {
        groups.entry(group_of(i)).or_default().push(i);
    }
    let came_back = |i: usize| {
        let list = &groups[&group_of(i)];
        let at = list.iter().position(|&x| x == i).unwrap_or(list.len());
        for &j in &list[at + 1..] {
            if times[j] - times[i] > DAY_MS {
                return false;
            }
            if times[j] > times[i] {
                return true;
            }
        }
        false
    };
    let mut respawns: HashMap<String, Vec<f64>> = HashMap::new();
    for (l, t) in lines.iter().zip(&times) {
        if str_is(l.get("relief"), "respawning") {
            let name = js_string(l.get("name"));
            respawns
                .entry(paren_name(&name).to_string())
                .or_default()
                .push(*t);
        }
    }
    let respawned = |i: usize| {
        let target = js_string(act_of(&lines[i]).and_then(|a| a.get("target")));
        let t = times[i];
        respawns
            .get(paren_name(&target))
            .is_some_and(|v| v.iter().any(|at| *at >= t && at - t <= BACK_MS))
    };
    let won: Vec<usize> = inside
        .iter()
        .copied()
        .filter(|&i| {
            act_done(&lines[i]) && !came_back(i) && !(act_is(&lines[i], "end") && respawned(i))
        })
        .collect();
    let removals: Vec<usize> = won
        .iter()
        .copied()
        .filter(|&i| act_is(&lines[i], "remove") && freed_bytes(&lines[i]).is_some_and(|b| b > 0.0))
        .collect();
    let removal_set: HashSet<usize> = removals.iter().copied().collect();
    let bytes = |i: usize| freed_bytes(&lines[i]).unwrap_or(0.0);
    let space: f64 = removals.iter().map(|&i| bytes(i)).sum();

    // A process ended more than once is one process.
    let mut ended: Vec<(String, f64)> = Vec::new();
    for &i in &won {
        if !act_is(&lines[i], "end") {
            continue;
        }
        let a = act_of(&lines[i]);
        let key = map_key(a.and_then(|a| a.get("target")), i);
        let mb = a
            .and_then(|a| a.get("freedMb"))
            .and_then(Json::as_f64)
            .unwrap_or(0.0);
        match ended.iter_mut().find(|(k, _)| *k == key) {
            Some(e) => e.1 = mb,
            None => ended.push((key, mb)),
        }
    }
    let memory: f64 = ended.iter().map(|(_, mb)| mb).sum();

    // Hot time: every spell cut to the window, joined where they overlap.
    let mut spans = Vec::new();
    for l in lines {
        for k in ["memorySpell", "cpuSpell"] {
            let Some(s) = l.get(k).filter(|s| truthy(Some(s))) else {
                continue;
            };
            let a = js_max(parse_time(s.get("start")), from);
            let b = js_min(parse_time(s.get("end")), to);
            if b > a {
                spans.push((a, b));
            }
        }
    }
    spans.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
    let hot_ms = joined_ms(&spans);

    // Disk: free space at each reading less everything cleared up to then.
    let mut sorted = inside.clone();
    sort_by_time(&mut sorted, &times);
    let mut cleared = 0.0;
    let mut left = Vec::new();
    for &i in &sorted {
        if removal_set.contains(&i) {
            cleared += bytes(i);
        }
        if let Some(low) = finite(lines[i].get("disk").and_then(|d| d.get("lowestBytes"))) {
            left.push((times[i], low - cleared));
        }
    }
    let full = if let Some(hit) = left.iter().find(|p| p.1 <= 0.0) {
        iso_of(hit.0)
    } else if left.len() > 1 {
        let (t0, v0) = left[0];
        let (t1, v1) = left[left.len() - 1];
        let slope = (v1 - v0) / (t1 - t0);
        if slope < 0.0 {
            iso_of(t1 + v1 / -slope)
        } else {
            None
        }
    } else {
        None
    };

    let share = |field: &str| {
        let mut by = Vec::new();
        for &i in &removals {
            add_share(&mut by, maker_name(&lines[i], field), bytes(i));
        }
        render_shares(by, space)
    };
    let makers = (!removals.is_empty())
        .then(|| Val::Text(format!("[{},{}]", share("company"), share("source"))));
    [
        (space > 0.0).then_some(Val::Num(space)),
        full.map(Val::Text),
        (memory > 0.0).then_some(Val::Num(memory)),
        (hot_ms > 0.0).then(|| Val::Num(js_round(hot_ms / 1000.0))),
        makers,
    ]
}

/// One case compared: true when both sides hold a value and the two are equal.
#[derive(Clone, Debug, PartialEq)]
pub struct Compared {
    pub case: &'static str,
    pub ok: bool,
    pub plain: Option<Val>,
    pub panel: Option<Val>,
    /// "none in window" when both sides are empty and the logs hold acts.
    pub reason: Option<&'static str>,
}

/// Compares the plain sums with the panel's numbers over `window` ending at the minute of `now` (`compareHelp`).
/// `None` for a window that is not one of `6h`, `1d`, `1w`, `1mo`.
pub fn compare_help(dir: &Path, now: i64, window: &str) -> Option<Vec<Compared>> {
    let ms = window_ms(window)?;
    let to = now.div_euclid(MINUTE) * MINUTE;
    let (from, to) = ((to - ms) as f64, to as f64);
    let log = plain_log(dir);
    let has_acts = log
        .iter()
        .any(|l| matches!(l.get("act"), Some(Json::Obj(_))));
    let plain = plain_values(&log, from, to);
    let panel = panel_values(&panel_log(dir), from, to);
    Some(
        HELP_CASES
            .iter()
            .zip(plain)
            .zip(panel)
            .map(|((case, plain), panel)| {
                let none = has_acts && plain.is_none() && panel.is_none();
                Compared {
                    case,
                    ok: none || (plain.is_some() && panel.is_some() && plain == panel),
                    plain,
                    panel,
                    reason: none.then_some("none in window"),
                }
            })
            .collect(),
    )
}

/// The help line of one case, with its newline.
pub fn render_help(at_ms: i64, r: &Compared) -> String {
    render_help_of(at_ms, r.case, r.ok, &r.plain, &r.panel, r.reason)
}

fn val_json(v: &Option<Val>, out: &mut String) {
    match v {
        None => out.push_str("null"),
        Some(Val::Num(n)) => out.push_str(&js_num(*n)),
        Some(Val::Text(t)) => json_string(t, out),
    }
}

fn render_help_of(
    at_ms: i64,
    case: &str,
    ok: bool,
    plain: &Option<Val>,
    panel: &Option<Val>,
    reason: Option<&str>,
) -> String {
    let mut out = String::from("{\"at\":");
    json_string(&iso(at_ms), &mut out);
    out.push_str(",\"check\":\"help\",\"case\":");
    json_string(case, &mut out);
    out.push_str(&format!(",\"ok\":{ok},\"plain\":"));
    val_json(plain, &mut out);
    out.push_str(",\"panel\":");
    val_json(panel, &mut out);
    if let Some(r) = reason {
        out.push_str(",\"reason\":");
        json_string(r, &mut out);
    }
    out.push_str("}\n");
    out
}

/// True when `results.jsonl` (or its older copy) holds a `help` line at or after `since`.
fn help_written_since(dir: &Path, since: i64) -> bool {
    read_log(&dir.join(crate::fullpass::FILE))
        .iter()
        .any(|r| time_of(r) >= since as f64 && str_is(r.get("check"), "help"))
}

/// The hourly step (`checkHelp`): one line for each case over `window`, written once an hour. Gives the lines
/// written; none when a `help` line of this hour is there or the window is unknown.
pub fn check_help(dir: &Path, now: i64, window: &str) -> Vec<String> {
    if help_written_since(dir, now.div_euclid(HOUR) * HOUR) {
        return Vec::new();
    }
    let Some(results) = compare_help(dir, now, window) else {
        return Vec::new();
    };
    results
        .iter()
        .map(|r| {
            let line = render_help(now, r);
            append_line(dir, &line);
            line
        })
        .collect()
}

// ---- finds-finished (ops/finds-finished.mjs) ----

/// Finished things planted in one run, at the least.
pub const MIN_COUNT: usize = 100;
/// Misses above this share of the finished things fail a run.
pub const MISS_LIMIT: f64 = 0.05;
/// A scheduled run stops after this long and writes no line; a lock older than this is a dead run's.
pub const MAX_RUN_MS: i64 = 45 * MINUTE;
/// The lock of a scheduled run in the settings folder.
pub const LOCK: &str = "finds-finished.lock";
/// The label of the hourly job.
pub const FINDS_FINISHED_LABEL: &str = "dev.swarmjanitor.finds-finished";

/// What one planted pair showed: the act took on the finished item; the item to keep is as it was.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outcome {
    pub finished_acted: bool,
    pub keep_stays: bool,
}

/// One run's counts, the misses by kind and the line written.
#[derive(Clone, Debug, PartialEq)]
pub struct Finds {
    pub cleared: u64,
    pub missed: u64,
    pub lost: u64,
    pub by_kind: Vec<(String, u64)>,
    pub line: String,
    pub ok: bool,
}

/// The `finds-finished` line, with its newline.
pub fn render_finds(at_ms: i64, engine: &str, cleared: u64, missed: u64, fault: bool) -> String {
    let mut out = String::from("{\"at\":");
    json_string(&iso(at_ms), &mut out);
    out.push_str(",\"check\":\"finds-finished\",\"engine\":");
    json_string(engine, &mut out);
    out.push_str(&format!(",\"cleared\":{cleared},\"missed\":{missed}"));
    if fault {
        out.push_str(",\"fault\":true");
    }
    out.push_str("}\n");
    out
}

/// Runs `check` over `rules` in turn for `count` finished things and writes the one line (`findsFinished`). A check
/// that fails counts as a miss with the kept item kept. `Err` when the run goes over `max_ms`: then no line is written.
pub fn finds_finished(
    dir: &Path,
    engine: &str,
    rules: &[String],
    count: usize,
    check: &mut dyn FnMut(&str) -> Result<Outcome, String>,
    now: &mut dyn FnMut() -> i64,
    max_ms: Option<i64>,
) -> Result<Finds, String> {
    let started = now();
    let (mut cleared, mut missed, mut lost) = (0u64, 0u64, 0u64);
    let mut by_kind: Vec<(String, u64)> = Vec::new();
    for i in 0..if rules.is_empty() { 0 } else { count } {
        if max_ms.is_some_and(|m| now() - started > m) {
            return Err("finds-finished: cut short, no line written".into());
        }
        let rule = &rules[i % rules.len()];
        let r = check(rule).unwrap_or(Outcome {
            finished_acted: false,
            keep_stays: true,
        });
        if r.finished_acted {
            cleared += 1;
        } else {
            missed += 1;
            match by_kind.iter_mut().find(|(n, _)| n == rule) {
                Some(e) => e.1 += 1,
                None => by_kind.push((rule.clone(), 1)),
            }
        }
        if !r.keep_stays {
            lost += 1;
        }
    }
    let line = render_finds(now(), engine, cleared, missed, lost > 0);
    append_line(dir, &line);
    let total = cleared + missed;
    let ok = lost == 0 && total > 0 && missed as f64 / total as f64 <= MISS_LIMIT;
    Ok(Finds {
        cleared,
        missed,
        lost,
        by_kind,
        line,
        ok,
    })
}

/// How a scheduled run ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Another run holds a fresh lock: nothing was done.
    Skipped,
    Done(Finds),
    /// The rules could not be loaded, or the run went over its cap: no line.
    Failed(String),
}

fn write_lock(dir: &Path, text: &str) -> std::io::Result<()> {
    crate::replace::replace(&dir.join(LOCK), |w| {
        use std::io::Write;
        w.write_all(text.as_bytes())
    })
}

/// The scheduled run (`scheduled`): skipped when a lock younger than `max_ms` is held, else the lock is taken,
/// `load` gives the rules and the run writes its line once. The lock is freed at the end by emptying it (an empty
/// lock reads as 0, which is never fresh); the no-harm scan keeps file removal out of this module.
pub fn scheduled(
    dir: &Path,
    engine: &str,
    count: usize,
    load: &mut dyn FnMut() -> Result<Vec<String>, String>,
    check: &mut dyn FnMut(&str) -> Result<Outcome, String>,
    now: &mut dyn FnMut() -> i64,
    max_ms: i64,
) -> Status {
    if let Ok(text) = std::fs::read_to_string(dir.join(LOCK)) {
        if ((now() as f64) - js_number(&text)) < max_ms as f64 {
            return Status::Skipped;
        }
    }
    let r = write_lock(dir, &now().to_string())
        .map_err(|e| e.to_string())
        .and_then(|()| load())
        .and_then(|rules| finds_finished(dir, engine, &rules, count, check, now, Some(max_ms)));
    let _ = write_lock(dir, "");
    match r {
        Ok(f) => Status::Done(f),
        Err(e) => Status::Failed(e),
    }
}

/// The `findsFinished` setting.
#[derive(Clone, Debug, PartialEq)]
pub enum Config {
    Off,
    On,
    Error(String),
}

/// True when `root` is a git checkout that holds the check.
pub fn is_checkout(root: &Path) -> bool {
    root.join(".git").exists() && root.join("ops").join("finds-finished.mjs").exists()
}

/// The `findsFinished` setting of settings folder `dir` (`findsFinishedConfig`): with no setting the check is on
/// exactly when `root` is a checkout that holds it; `false` turns it off; any value but a flag is an error.
pub fn finds_finished_config(dir: &Path, root: Option<&Path>) -> Config {
    let value = std::fs::read_to_string(dir.join("settings.json"))
        .ok()
        .and_then(|t| json::parse(&t))
        .filter(Json::is_object)
        .and_then(|v| v.get("findsFinished").cloned());
    match value {
        None => {
            if root.is_some_and(is_checkout) {
                Config::On
            } else {
                Config::Off
            }
        }
        Some(Json::Bool(false)) => Config::Off,
        Some(Json::Bool(true)) => Config::On,
        Some(_) => Config::Error("findsFinished: must be true or false".into()),
    }
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The launchd agent of the check (`findsFinishedPlist`): a run at load and every hour, at the lowest priority.
pub fn finds_finished_plist(checkout: &Path, node: &str, log_file: &str) -> String {
    let script = checkout.join("ops").join("finds-finished.mjs");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key><string>{FINDS_FINISHED_LABEL}</string>
	<key>ProgramArguments</key>
	<array><string>{}</string><string>{}</string><string>--scheduled</string></array>
	<key>RunAtLoad</key><true/>
	<key>StartInterval</key><integer>3600</integer>
	<key>Nice</key><integer>15</integer>
	<key>ProcessType</key><string>Background</string>
	<key>LowPriorityIO</key><true/>
	<key>StandardOutPath</key><string>{}</string>
	<key>StandardErrorPath</key><string>{}</string>
</dict>
</plist>
"#,
        xml(node),
        xml(&script.to_string_lossy()),
        xml(log_file),
        xml(log_file)
    )
}

// ---- the entry point ----

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let i = args.iter().position(|a| a == name)?;
    args.get(i + 1).map(String::as_str)
}

/// Runs one check over settings folder `dir` at `now_ms`: `help [--window 6h|1d|1w|1mo]` (the hourly step, 6 hours
/// by default) or `finds-finished [--count N] [--scheduled]`. Gives the lines written, each with its newline.
///
/// `finds-finished` needs the planted pairs (real processes and folders put through the engine's own pass, Node's
/// `test/_lib/planted.mjs`); they are not in Rust yet, so loading them fails, as a Node run fails when its rules
/// cannot load: no line is written. `finds_finished` and `scheduled` take the pairs' check once it exists.
pub fn run(dir: &Path, now_ms: i64, args: &[String]) -> Vec<String> {
    match args.first().map(String::as_str) {
        Some("help") => check_help(dir, now_ms, flag(args, "--window").unwrap_or("6h")),
        Some("finds-finished") => {
            let asked = flag(args, "--count").map_or(f64::NAN, js_number);
            let count = if asked.is_finite() && asked > MIN_COUNT as f64 {
                asked as usize
            } else {
                MIN_COUNT
            };
            let mut load =
                || Err::<Vec<String>, String>("the planted pairs are not in Rust".into());
            let mut check = |_: &str| Err::<Outcome, String>("no planted pair".into());
            let mut clock = || now_ms;
            if args.iter().any(|a| a == "--scheduled") {
                match scheduled(
                    dir, "rust", count, &mut load, &mut check, &mut clock, MAX_RUN_MS,
                ) {
                    Status::Done(f) => vec![f.line],
                    _ => Vec::new(),
                }
            } else {
                match load() {
                    Ok(rules) => {
                        finds_finished(dir, "rust", &rules, count, &mut check, &mut clock, None)
                            .map(|f| vec![f.line])
                            .unwrap_or_default()
                    }
                    Err(_) => Vec::new(),
                }
            }
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_as_javascript() {
        assert_eq!(js_round(2.5), 3.0);
        assert_eq!(js_round(-2.5), -2.0);
        assert_eq!(js_round(0.49999999999999994), 0.0);
        assert_eq!(js_round(46.66), 47.0);
    }

    #[test]
    fn numbers_and_texts_as_javascript() {
        assert_eq!(js_num(15e9), "15000000000");
        assert_eq!(js_num(46.7), "46.7");
        assert_eq!(js_num(-0.0), "0");
        assert_eq!(js_number(""), 0.0);
        assert_eq!(js_number(" 12 "), 12.0);
        assert!(js_number("abc").is_nan());
        assert!(js_number("inf").is_nan());
        assert_eq!(js_string(None), "undefined");
        assert_eq!(js_string(Some(&Json::Num(4101.0))), "4101");
    }

    #[test]
    fn names_lose_their_pid() {
        assert_eq!(strip_pid("4101 (node a.mjs)"), "(node a.mjs)");
        assert_eq!(strip_pid("node a.mjs"), "node a.mjs");
        assert_eq!(paren_name("4101 (node a.mjs)"), "node a.mjs");
        assert_eq!(paren_name("4101 node"), "4101 node");
        assert_eq!(paren_name("(node)"), "(node)");
    }

    #[test]
    fn lines_hold_the_node_keys_in_order() {
        assert_eq!(
            render_help_of(0, "space", true, &None, &None, Some("none in window")),
            "{\"at\":\"1970-01-01T00:00:00.000Z\",\"check\":\"help\",\"case\":\"space\",\"ok\":true,\"plain\":null,\"panel\":null,\"reason\":\"none in window\"}\n"
        );
        assert_eq!(
            render_finds(0, "node", 99, 1, true),
            "{\"at\":\"1970-01-01T00:00:00.000Z\",\"check\":\"finds-finished\",\"engine\":\"node\",\"cleared\":99,\"missed\":1,\"fault\":true}\n"
        );
    }

    #[test]
    fn spans_join_where_they_overlap() {
        assert_eq!(joined_ms(&[(0.0, 10.0), (5.0, 12.0), (20.0, 23.0)]), 15.0);
        assert_eq!(joined_ms(&[]), 0.0);
    }

    /// The same planted data as `test/help-empty-window.test.mjs`: no clear in the 6 hours, a clear 30 hours back, and
    /// two hot spells that join to 5 hours (18000 seconds, the number Node gives).
    #[test]
    fn empty_window_agrees() {
        let now: i64 = 1_798_113_600_000; // 2026-12-24T12:00:00Z
        let h = HOUR;
        let at = |ms: i64| iso(ms);
        let lines = [
            format!("{{\"at\":\"{}\",\"act\":{{\"act\":\"remove\",\"subject\":\"folder\",\"rule\":\"test-folders\",\"target\":\"/w/a\",\"done\":true,\"freedBytes\":2000000000,\"maker\":{{\"company\":\"Co\",\"source\":\"s/a\"}}}}}}", at(now - 30 * h)),
            format!("{{\"at\":\"{}\",\"self\":{{\"rssMb\":40}}}}", at(now - 5 * h)),
            format!("{{\"at\":\"{}\",\"memorySpell\":{{\"start\":\"{}\",\"end\":\"{}\"}}}}", at(now - 2 * h), at(now - 7 * h), at(now - 2 * h)),
            format!("{{\"at\":\"{}\",\"cpuSpell\":{{\"start\":\"{}\",\"end\":\"{}\"}}}}", at(now - h), at(now - 7 * h / 2), at(now - h)),
        ];
        let dir = std::env::temp_dir().join(format!("help-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("engine.log"), lines.join("\n") + "\n").unwrap();
        let got = compare_help(&dir, now, "6h").unwrap();
        assert!(got.iter().all(|r| r.ok), "{got:?}");
        let hot = got.iter().find(|r| r.case == "hot-time").unwrap();
        assert_eq!(hot.plain, Some(Val::Num(18000.0)));
        assert_eq!(hot.panel, Some(Val::Num(18000.0)));
        assert_eq!(
            got.iter()
                .filter(|r| r.reason == Some("none in window"))
                .count(),
            4
        );
        // one side empty stays false; a log with no act proves nothing
        std::fs::write(dir.join("engine.log"), lines[1..].join("\n") + "\n").unwrap();
        let bare = compare_help(&dir, now, "6h").unwrap();
        assert!(bare.iter().filter(|r| r.case != "hot-time").all(|r| !r.ok));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two logs hold the same hot spell, the second ending 1.5 seconds later: both sums read 3602 seconds.
    #[test]
    fn twin_spells_give_the_same_hot_time() {
        let now: i64 = 1_798_113_600_000;
        let h = HOUR;
        let at = |ms: i64| iso(ms);
        let act = format!("{{\"at\":\"{}\",\"act\":{{\"act\":\"remove\",\"subject\":\"folder\",\"rule\":\"test-folders\",\"target\":\"/w/a\",\"done\":true,\"freedBytes\":2000000000,\"maker\":{{\"company\":\"Co\",\"source\":\"s/a\"}}}}}}", at(now - 3 * h));
        let (s, e) = (now - 5 * h, now - 4 * h);
        let node = format!(
            "{{\"at\":\"{}\",\"memorySpell\":{{\"start\":\"{}\",\"end\":\"{}\"}}}}",
            at(e),
            at(s),
            at(e)
        );
        let light = format!(
            "{{\"at\":\"{}\",\"memorySpell\":{{\"start\":\"{}\",\"end\":\"{}\"}}}}",
            at(e + 1500),
            at(s),
            at(e + 1500)
        );
        let dir = std::env::temp_dir().join(format!("help-twin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("engine.log"), format!("{act}\n{node}\n")).unwrap();
        std::fs::write(dir.join("rust.log"), format!("{light}\n")).unwrap();
        let got = compare_help(&dir, now, "6h").unwrap();
        let hot = got.iter().find(|r| r.case == "hot-time").unwrap();
        assert_eq!(hot.plain, Some(Val::Num(3602.0)));
        assert_eq!(hot.panel, Some(Val::Num(3602.0)));
        assert!(hot.ok, "{hot:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_windows_are_refused() {
        assert_eq!(window_ms("6h"), Some(6 * HOUR));
        assert_eq!(window_ms("2h"), None);
    }
}
