//! The check "outside", in Rust: the 11 scorecard numbers of the Rust engine measured from outside Swarm Janitor, one
//! line for each in `results.jsonl` (`src/outside-check.mjs`, its scheduled form `ops/outside-check.mjs`):
//! `{"at","check":"outside","engine":"rust","case","ok","reason","node","rust","outside"}`.
//!
//! Three values for each number, over the same hours:
//!   node     the app's scorecard over the Node engine's log alone;
//!   rust     the app's scorecard over the Rust engine's log alone (what the app shows once Rust cleans);
//!   outside  a reading that shares no code with the app or the score check: the raw log lines, then the machine itself
//!            (does the removed folder exist again, does the ended program's id run again under its name, what does
//!            `ps` say of the engine's memory and CPU).
//!
//! This file shares no code with the cleaning: it names no module of the crate but `json` (the reader) and
//! `fullpass::append_line` (the one writer of `results.jsonl`); the app's scorecard it compares with is written out here
//! again from `src/api.mjs` and `src/after.mjs`. The machine is read through `Probes`, so a test gives an invented one.
//! It only reads (the logs, `ps`, `footprint`, `du`, `lsof`) and writes `results.jsonl`, its own `outside-du.json` and
//! its lock `outside-check.lock`; it never ends or removes anything of the user's.

use crate::fullpass::append_line;
use crate::json::{parse, Json};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const HOUR: f64 = 3_600_000.0;
const DAY: f64 = 86_400_000.0;
const MIN: i64 = 60_000;
/// Relief names a process as respawning when it is seen again this soon after its end (`src/after.mjs`, BACK_MS).
const BACK_MS: f64 = 600_000.0;
/// The engine looks at each removal again this long after it; a removal younger than this has had no look yet, so a
/// folder that is back at its path is not yet a reading of the removal.
/// The self line states its CPU share over about a minute; the outside reading covers the same span.
const SELF_WINDOW_MS: u64 = 60_000;
const BATCH: usize = 25;
const DU_BUDGET_MS: i64 = 90_000;
/// A scheduled run that finds a lock younger than this is skipped; an older lock is a dead run's.
pub const MAX_RUN_MS: i64 = 45 * 60_000;
pub const LOCK_FILE: &str = "outside-check.lock";
pub const DU_FILE: &str = "outside-du.json";
pub const HOURS_ERROR: &str = "--hours is 6, 24, 168 or 720";

/// The 11 numbers, in the order of the lines.
pub const CASES: [&str; 11] = [
    "right",
    "wrong",
    "missed",
    "left-alone",
    "disk-freed",
    "memory-used",
    "processor-used",
    "memory-cleared",
    "programs-stopped",
    "processor-recovered",
    "hot-times",
];
const RIGHT: usize = 0;
const WRONG: usize = 1;
const MISSED: usize = 2;
const LEFT_ALONE: usize = 3;
const DISK_FREED: usize = 4;
const MEMORY_USED: usize = 5;
const PROCESSOR_USED: usize = 6;
const MEMORY_CLEARED: usize = 7;
const PROGRAMS_STOPPED: usize = 8;
const PROCESSOR_RECOVERED: usize = 9;
const HOT_TIMES: usize = 10;

/// The 11 numbers by case; `None` is a number that was not measured.
pub type Numbers = [Option<f64>; 11];

/// A count or a sum must match exactly. Memory and processor are readings of a moving program: the app's number is the
/// highest line or the mean of lines over the window, the outside one a single `ps` reading, so they agree within a
/// band `(abs, rel)`.
pub fn band(case: &str) -> Option<(f64, f64)> {
    match case {
        "memory-used" => Some((2.0, 0.25)),
        "processor-used" => Some((0.5, 0.5)),
        "missed" => Some((5.0, 0.05)),
        "left-alone" => Some((0.05, 0.1)),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// JavaScript's own rules, as the Node check reads its values.

/// JavaScript's white space (`\s`, `trim`).
fn js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// A character `.` does not match in a JavaScript pattern.
fn line_end(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(js_space)
}

/// A field of an object (the last of two with one name, as `JSON.parse` keeps); `None` for anything else.
fn field<'a>(v: &'a Json, key: &str) -> Option<&'a Json> {
    match v {
        Json::Obj(o) => o.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn get<'a>(v: Option<&'a Json>, key: &str) -> Option<&'a Json> {
    v.and_then(|v| field(v, key))
}

/// `Boolean(v)`.
fn truthy(v: Option<&Json>) -> bool {
    match v {
        None | Some(Json::Null) | Some(Json::Bool(false)) => false,
        Some(Json::Num(n)) => *n != 0.0 && !n.is_nan(),
        Some(Json::Str(s)) => !s.is_empty(),
        _ => true,
    }
}

/// `v ?? fallback` reads `None` for null and undefined.
fn nullish(v: Option<&Json>) -> Option<&Json> {
    v.filter(|v| !matches!(v, Json::Null))
}

/// The value when it is a finite number (`Number.isFinite`).
fn finite(v: Option<&Json>) -> Option<f64> {
    match v {
        Some(Json::Num(n)) if n.is_finite() => Some(*n),
        _ => None,
    }
}

fn is_str(v: Option<&Json>, s: &str) -> bool {
    matches!(v, Some(Json::Str(x)) if x == s)
}

/// `String(n)` of a number.
pub fn num_str(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    if n == 0.0 {
        return "0".into();
    }
    let a = n.abs();
    if !(1e-6..1e21).contains(&a) {
        let t = format!("{n:e}");
        return match t.split_once('e') {
            Some((m, e)) if !e.starts_with('-') => format!("{m}e+{e}"),
            _ => t,
        };
    }
    format!("{n}")
}

/// `String(v)` (`undefined` for a missing value).
fn js_string(v: Option<&Json>) -> String {
    match v {
        None => "undefined".into(),
        Some(Json::Null) => "null".into(),
        Some(Json::Bool(b)) => b.to_string(),
        Some(Json::Num(n)) => num_str(*n),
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

/// `Math.round`: halves go up.
fn js_round(x: f64) -> f64 {
    let f = x.floor();
    if x - f >= 0.5 {
        f + 1.0
    } else {
        f
    }
}

/// `Number(text)` of a string.
pub fn js_number(text: &str) -> f64 {
    let t = js_trim(text);
    if t.is_empty() {
        return 0.0;
    }
    for (p, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ] {
        if let Some(d) = t.strip_prefix(p) {
            return u128::from_str_radix(d, radix).map_or(f64::NAN, |v| v as f64);
        }
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    if t.bytes()
        .any(|b| b.is_ascii_alphabetic() && b != b'e' && b != b'E')
    {
        return f64::NAN;
    }
    t.parse().unwrap_or(f64::NAN)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `new Date(ms).toISOString()`.
pub fn iso(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rest = ms.rem_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let year = if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else if y < 0 {
        format!("-{:06}", -y)
    } else {
        format!("+{y:06}")
    };
    format!(
        "{year}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3_600_000,
        rest / 60_000 % 60,
        rest / 1000 % 60,
        rest % 1000
    )
}

/// `Date.parse` of the ISO forms the logs hold (`YYYY[-MM[-DD]][THH:mm[:ss[.sss]]][Z|±HH:mm]`); NaN for anything
/// else. A time with no offset is read as UTC (JavaScript reads it in local time; the logs always write `Z`).
pub fn date_parse(v: Option<&Json>) -> f64 {
    match v {
        Some(Json::Str(s)) => parse_iso(s).map_or(f64::NAN, |ms| ms as f64),
        _ => f64::NAN,
    }
}

fn parse_iso(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let mut i = 0;
    let digits = |i: &mut usize, n: usize| -> Option<i64> {
        let part = b.get(*i..*i + n)?;
        if !part.iter().all(u8::is_ascii_digit) {
            return None;
        }
        *i += n;
        std::str::from_utf8(part).ok()?.parse().ok()
    };
    let year = match b.first()? {
        b'+' | b'-' => {
            let neg = b[0] == b'-';
            i = 1;
            let y = digits(&mut i, 6)?;
            if neg && y == 0 {
                return None;
            }
            if neg {
                -y
            } else {
                y
            }
        }
        _ => digits(&mut i, 4)?,
    };
    let (mut month, mut day) = (1, 1);
    if b.get(i) == Some(&b'-') {
        i += 1;
        month = digits(&mut i, 2)?;
        if b.get(i) == Some(&b'-') {
            i += 1;
            day = digits(&mut i, 2)?;
        }
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (mut h, mut mi, mut sec, mut ms) = (0, 0, 0, 0);
    let mut offset = 0;
    if matches!(b.get(i), Some(b'T' | b't')) {
        i += 1;
        h = digits(&mut i, 2)?;
        if b.get(i) != Some(&b':') {
            return None;
        }
        i += 1;
        mi = digits(&mut i, 2)?;
        if b.get(i) == Some(&b':') {
            i += 1;
            sec = digits(&mut i, 2)?;
            if b.get(i) == Some(&b'.') {
                i += 1;
                let start = i;
                while b.get(i).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                }
                if i == start {
                    return None;
                }
                let frac = &s[start..i.min(start + 3)];
                ms = format!("{frac:0<3}").parse().ok()?;
            }
        }
        match b.get(i) {
            Some(b'Z' | b'z') => i += 1,
            Some(sign @ (b'+' | b'-')) => {
                let neg = *sign == b'-';
                i += 1;
                let oh = digits(&mut i, 2)?;
                if b.get(i) != Some(&b':') {
                    return None;
                }
                i += 1;
                let om = digits(&mut i, 2)?;
                if oh > 23 || om > 59 {
                    return None;
                }
                offset = (oh * 60 + om) * 60_000 * if neg { -1 } else { 1 };
            }
            _ => {}
        }
        if h > 24 || mi > 59 || sec > 59 || (h == 24 && (mi > 0 || sec > 0 || ms > 0)) {
            return None;
        }
    }
    if i != b.len() {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(days * 86_400_000 + h * 3_600_000 + mi * 60_000 + sec * 1000 + ms - offset)
}

/// `/^(\d+)<gap>\((.*)\)$/` on a target: the id and the name inside the brackets. `loose` lets the gap be any white
/// space (`\s*`); otherwise it is exactly one space.
fn id_and_name(text: &str, loose: bool) -> Option<(&str, &str)> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let rest = &text[digits..];
    let rest = if loose {
        rest.trim_start_matches(js_space)
    } else {
        rest.strip_prefix(' ')?
    };
    let inner = rest.strip_prefix('(')?.strip_suffix(')')?;
    if inner.chars().any(line_end) {
        return None;
    }
    Some((&text[..digits], inner))
}

/// `String(target).replace(/^\d+\s*\((.*)\)$/, "$1")`: the program's name of an ended target.
fn name_of(target: Option<&Json>) -> String {
    let t = js_string(target);
    match id_and_name(&t, true) {
        Some((_, name)) => name.to_string(),
        None => t,
    }
}

/// `path.basename` (POSIX).
fn basename(p: &str) -> &str {
    let p = p.trim_end_matches('/');
    p.rsplit('/').next().unwrap_or("")
}

fn split_ws(s: &str) -> Vec<&str> {
    let parts: Vec<&str> = s.split(js_space).filter(|t| !t.is_empty()).collect();
    if parts.is_empty() {
        vec![""]
    } else {
        parts
    }
}

/// The short name of a command (`label` of `src/names.mjs`): the program, and for a script host or shell its script.
pub fn label(command: &str) -> String {
    let cmd = js_trim(command);
    let mut t = split_ws(cmd);
    if cmd.starts_with('/') {
        for (i, _) in cmd.match_indices(' ').filter(|(i, _)| *i > 0) {
            if Path::new(&cmd[..i]).exists() {
                t = vec![&cmd[..i]];
                t.extend(split_ws(js_trim(&cmd[i + 1..])));
                break;
            }
        }
    }
    let head = basename(t[0]);
    let host = matches!(head, "node" | "bash" | "sh" | "zsh" | "bun" | "deno")
        || head
            .strip_prefix("python")
            .is_some_and(|d| d.bytes().all(|b| b.is_ascii_digit()));
    match t.get(1) {
        Some(arg) if host && !arg.is_empty() && !arg.starts_with('-') => {
            format!("{head} {}", basename(arg))
        }
        _ => head.to_string(),
    }
}

/// `[[dd-]hh:]mm:ss(.ss)` as seconds (a `ps` time).
pub fn seconds(text: &str) -> Option<f64> {
    let (days, rest) = match text.split_once('-') {
        Some((d, r)) => (Some(d), r),
        None => (None, text),
    };
    let num =
        |s: &str| (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| js_number(s));
    let days = match days {
        Some(d) => num(d)?,
        None => 0.0,
    };
    let parts: Vec<&str> = rest.split(':').collect();
    let (h, m, s) = match parts[..] {
        [m, s] => (0.0, num(m)?, s),
        [h, m, s] => (num(h)?, num(m)?, s),
        _ => return None,
    };
    let sec = match s.split_once('.') {
        Some((a, b)) => {
            num(a)?;
            num(b)?;
            js_number(s)
        }
        None => num(s)?,
    };
    Some(days * 86400.0 + h * 3600.0 + m * 60.0 + sec)
}

// ---------------------------------------------------------------------------------------------------------------
// Reading the logs.

fn read_text(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Every line of a log and its rolled copy (rolled first) that parses as JSON, of any type: the raw reading.
fn raw_lines(dir: &Path, name: &str) -> Vec<Json> {
    let mut out = Vec::new();
    for f in [format!("{name}.1"), name.to_string()] {
        let Some(text) = read_text(&dir.join(f)) else {
            continue;
        };
        out.extend(text.split('\n').filter_map(parse));
    }
    out
}

/// The object lines of a log and its rolled copy, oldest first (`jsonlLog.read`).
fn read_log(dir: &Path, name: &str) -> Vec<Json> {
    raw_lines(dir, name)
        .into_iter()
        .filter(|l| matches!(l, Json::Obj(_)))
        .collect()
}

fn read_json(path: &Path) -> Option<Json> {
    parse(&read_text(path)?)
}

fn time_of(l: &Json) -> f64 {
    date_parse(field(l, "at"))
}

/// The lines the app reads from a settings folder that holds only these engine logs (`readEngineLog`): the Node log,
/// and the act, spell and `self` lines of the Rust log, both in time order.
fn engine_log(dir: &Path, node: bool) -> Vec<Json> {
    if node {
        return read_log(dir, "engine.log");
    }
    let mut acts: Vec<(f64, Json)> = read_log(dir, "rust.log")
        .into_iter()
        .filter(|l| {
            ["act", "memorySpell", "cpuSpell", "self"]
                .iter()
                .any(|k| truthy(field(l, k)))
        })
        .map(|l| {
            let t = time_of(&l);
            (if t.is_nan() { 0.0 } else { t }, l)
        })
        .collect();
    acts.sort_by(|a, b| a.0.total_cmp(&b.0));
    acts.into_iter().map(|(_, l)| l).collect()
}

// ---------------------------------------------------------------------------------------------------------------
// The app's scorecard (`src/api.mjs` scorecard, `src/after.mjs` afterNumbers), over one engine's log.

/// The spells of `kind` that touch [from, to) as `(start, end)` in ms, a spell both engines saw counted once.
fn spell_points(lines: &[Json], kind: &str, from: f64, to: f64) -> Vec<(f64, f64)> {
    let key = format!("{kind}Spell");
    let mut found: Vec<(f64, f64)> = lines
        .iter()
        .filter_map(|l| field(l, &key).filter(|s| truthy(Some(s))))
        .map(|s| (date_parse(field(s, "start")), date_parse(field(s, "end"))))
        .filter(|(s, e)| s.is_finite() && e.is_finite() && *s < to && *e >= from)
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut kept: Vec<(f64, f64)> = Vec::new();
    for p in found {
        let twin = kept
            .iter()
            .rev()
            .take_while(|k| k.0 >= p.0 - 2000.0)
            .any(|k| (k.1 - p.1).abs() <= 2000.0);
        if !twin {
            kept.push(p);
        }
    }
    kept
}

/// Whether the log reaches into [from, to): a line inside it, or a spell that spans part of it.
fn covers(lines: &[Json], from: f64, to: f64, spans: &[(f64, f64)]) -> bool {
    let mut hours = HashSet::new();
    for t in lines.iter().map(time_of) {
        if t >= from && t < to {
            hours.insert(((t - from) / HOUR).floor() as i64);
        }
    }
    for (s, e) in spans {
        let last = ((e.min(to - 1.0) - from) / HOUR).floor() as i64;
        let first = ((s.max(from) - from) / HOUR).floor() as i64;
        for h in first..=last {
            hours.insert(h);
        }
    }
    !hours.is_empty()
}

fn act_is(a: Option<&Json>, kind: &str) -> bool {
    is_str(get(a, "act"), kind)
}

fn done(l: &Json) -> bool {
    truthy(get(field(l, "act"), "done"))
}

/// `String(x).replace(/^\d+\s*/, "")`.
fn without_id(t: &str) -> &str {
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        t
    } else {
        t[digits..].trim_start_matches(js_space)
    }
}

/// The lines (by index) whose cleared thing came back within a day: the same folder removed again, or a process of the
/// same rule and name ended again.
fn came_back(lines: &[Json]) -> HashSet<usize> {
    let mut acts: Vec<(usize, f64, String)> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| {
            let a = field(l, "act");
            done(l) && (act_is(a, "remove") || act_is(a, "end")) && time_of(l).is_finite()
        })
        .map(|(i, l)| {
            let a = field(l, "act");
            let key = if is_str(get(a, "subject"), "process") {
                format!(
                    "process:{}:{}",
                    js_string(get(a, "rule")),
                    without_id(&js_string(get(a, "target")))
                )
            } else {
                format!("folder:{}", js_string(get(a, "target")))
            };
            (i, time_of(l), key)
        })
        .collect();
    acts.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut next: HashMap<&str, f64> = HashMap::new();
    let mut back = HashSet::new();
    for (i, t, key) in acts.iter().rev() {
        if let Some(later) = next.get(key.as_str()) {
            if later - t <= DAY {
                back.insert(*i);
            }
        }
        next.insert(key, *t);
    }
    back
}

/// The act lines of `inside` that won something: done, not come back within a day, and not an ended process that
/// respawned within BACK_MS.
fn won_lines(lines: &[Json], inside: &[usize]) -> Vec<usize> {
    let back = came_back(lines);
    let backs: Vec<(String, f64)> = lines
        .iter()
        .filter(|l| is_str(field(l, "relief"), "respawning"))
        .filter_map(|l| match field(l, "name") {
            Some(Json::Str(n)) => Some((label(n), time_of(l))),
            _ => None,
        })
        .collect();
    let respawned = |l: &Json| {
        let name = name_of(get(field(l, "act"), "target"));
        let t = time_of(l);
        backs
            .iter()
            .any(|(n, bt)| *n == name && *bt >= t && bt - t <= BACK_MS)
    };
    inside
        .iter()
        .copied()
        .filter(|&i| {
            let l = &lines[i];
            done(l) && !back.contains(&i) && !(act_is(field(l, "act"), "end") && respawned(l))
        })
        .collect()
}

/// A JavaScript `Map` key (SameValueZero): an object or array is its own key.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Undefined,
    Null,
    Bool(bool),
    Num(u64),
    Str(String),
    Own(usize),
}

fn key_of(v: Option<&Json>, own: usize) -> Key {
    match v {
        None => Key::Undefined,
        Some(Json::Null) => Key::Null,
        Some(Json::Bool(b)) => Key::Bool(*b),
        Some(Json::Num(n)) => Key::Num(if *n == 0.0 { 0 } else { n.to_bits() }),
        Some(Json::Str(s)) => Key::Str(s.clone()),
        Some(_) => Key::Own(own),
    }
}

/// A `Map` set over `items`: one entry for each key, in the order each key came first, holding the last value.
fn last_by_key(items: impl Iterator<Item = (Key, usize)>) -> Vec<usize> {
    let mut order: Vec<usize> = Vec::new();
    let mut at: HashMap<Key, usize> = HashMap::new();
    for (k, v) in items {
        match at.get(&k) {
            Some(&p) => order[p] = v,
            None => {
                at.insert(k, order.len());
                order.push(v);
            }
        }
    }
    order
}

fn sum_of<'a>(xs: impl Iterator<Item = Option<&'a Json>>) -> f64 {
    xs.fold(0.0, |n, x| n + finite(x).unwrap_or(0.0))
}

/// The median of a non-empty list of numbers.
fn median_of(xs: &[f64]) -> f64 {
    let mut v = xs.to_vec();
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n % 2 == 1 {
        v[(n - 1) / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// The app's memory-used and processor-used over the log lines `inside` (indexes): the median `rssMb` (what the app
/// shows) and the mean of the minute shares of the engine's own `self` lines. The engine that cleans reads its own lines: when the Rust
/// engine wrote any in the set, they stand.
fn own_usage(lines: &[Json], inside: &[usize]) -> (Option<f64>, Option<f64>) {
    let self_lines: Vec<&Json> = inside
        .iter()
        .map(|&i| &lines[i])
        .filter(|l| truthy(field(l, "self")))
        .collect();
    let rust_self = self_lines
        .iter()
        .any(|l| is_str(field(l, "engine"), "rust"));
    let selves: Vec<Option<&Json>> = self_lines
        .iter()
        .filter(|l| !rust_self || is_str(field(l, "engine"), "rust"))
        .map(|l| field(l, "self"))
        .collect();
    let mem: Vec<f64> = selves
        .iter()
        .filter_map(|s| finite(get(*s, "rssMb")))
        .collect();
    let cpu_pct: Vec<f64> = selves
        .iter()
        .filter_map(|s| finite(get(*s, "cpuPct")))
        .collect();
    if mem.is_empty() {
        (None, None)
    } else {
        let mean = (!cpu_pct.is_empty()).then(|| {
            js_round(cpu_pct.iter().fold(0.0, |n, p| n + p) / cpu_pct.len() as f64 * 100.0) / 100.0
        });
        (Some(median_of(&mem)), mean)
    }
}

/// The mean processor share of the self lines of `inside`, each weighted by the time it covers: from the line before it,
/// the first from `since`. `None` when there is no line with a share.
fn timed_cpu(lines: &[Json], inside: &[usize], since: f64) -> Option<f64> {
    let mut last = since;
    let (mut sum, mut span) = (0.0, 0.0);
    for &i in inside {
        let l = &lines[i];
        if !truthy(field(l, "self")) || !is_str(field(l, "engine"), "rust") {
            continue;
        }
        let t = time_of(l);
        let Some(p) = finite(get(field(l, "self"), "cpuPct")) else {
            continue;
        };
        if t.is_finite() && t > last {
            sum += p * (t - last);
            span += t - last;
            last = t;
        }
    }
    (span > 0.0).then(|| js_round(sum / span * 100.0) / 100.0)
}

/// The app's numbers of one log for the window [from, to); all `None` when the log does not reach into it.
fn after_numbers(lines: &[Json], from: f64, to: f64) -> Option<Numbers> {
    let memory = spell_points(lines, "memory", from, to);
    let cpu = spell_points(lines, "cpu", from, to);
    let spans: Vec<(f64, f64)> = memory.iter().chain(cpu.iter()).copied().collect();
    if !covers(lines, from, to, &spans) {
        return None;
    }
    let inside: Vec<usize> = (0..lines.len())
        .filter(|&i| {
            let t = time_of(&lines[i]);
            t >= from && t < to
        })
        .collect();
    let acts: Vec<usize> = inside
        .iter()
        .copied()
        .filter(|&i| done(&lines[i]))
        .collect();
    let act = |i: usize| field(&lines[i], "act");
    let won = won_lines(lines, &inside);
    let won_set: HashSet<usize> = won.iter().copied().collect();
    let removes = acts.iter().filter(|&&i| act_is(act(i), "remove")).count();
    // A process the log says it ended more than once (same target) is one process, judged by its last end.
    let ended_once = last_by_key(
        acts.iter()
            .filter(|&&i| act_is(act(i), "end"))
            .map(|&i| (key_of(nullish(get(act(i), "target")), i).or_own(i), i)),
    );
    let ended_won: Vec<usize> = ended_once
        .iter()
        .copied()
        .filter(|i| won_set.contains(i))
        .collect();
    let won_removes: Vec<usize> = won
        .iter()
        .copied()
        .filter(|&i| act_is(act(i), "remove"))
        .collect();
    let won_once = ended_won.len() + won_removes.len();
    let cleared_all = ended_once.len() + removes;

    let (own_mb, own_cpu) = own_usage(lines, &inside);

    let mut n: Numbers = [None; 11];
    n[RIGHT] = Some(won_once as f64);
    n[WRONG] = Some(cleared_all as f64 - won_once as f64);
    n[DISK_FREED] = Some(sum_of(
        won_removes.iter().map(|&i| get(act(i), "freedBytes")),
    ));
    n[MEMORY_CLEARED] = Some(sum_of(ended_won.iter().map(|&i| get(act(i), "freedMb"))));
    n[PROCESSOR_RECOVERED] =
        Some(js_round(sum_of(ended_won.iter().map(|&i| get(act(i), "freedCpuPct"))) * 10.0) / 10.0);
    n[MEMORY_USED] = own_mb;
    n[PROCESSOR_USED] = own_cpu;
    n[PROGRAMS_STOPPED] = Some(ended_once.len() as f64);
    n[HOT_TIMES] = Some((memory.len() + cpu.len()) as f64);
    Some(n)
}

impl Key {
    /// `a.target ?? a`: a missing target is the act itself.
    fn or_own(self, own: usize) -> Key {
        match self {
            Key::Undefined | Key::Null => Key::Own(own),
            k => k,
        }
    }
}

fn rows_of(status: Option<&Json>) -> Result<Vec<&Json>, String> {
    match nullish(get(status, "rows")) {
        None => Ok(Vec::new()),
        Some(Json::Arr(a)) => Ok(a.iter().collect()),
        Some(Json::Str(_)) => Ok(Vec::new()),
        Some(_) => Err("rows is not iterable".into()),
    }
}

fn add_count(v: Option<&Json>) -> f64 {
    match nullish(v) {
        Some(Json::Num(n)) => *n,
        Some(Json::Bool(b)) => f64::from(u8::from(*b)),
        _ => 0.0,
    }
}

/// `missed` and `unclassifiedGb` of the last walk (`walkNumbers` of `src/api.mjs`).
fn walk_numbers(status: Option<&Json>) -> Result<(f64, Option<f64>), String> {
    let (mut missed, mut bytes, mut sized, mut found) = (0.0, 0.0, 0.0, 0.0);
    for row in rows_of(status)? {
        if matches!(row, Json::Null) {
            return Err("Cannot read properties of null (reading 'counts')".into());
        }
        missed += add_count(get(field(row, "counts"), "clearable"));
        for st in ["backstop", "never", "kept"] {
            bytes += finite(get(field(row, "bytes"), st)).unwrap_or(0.0);
            sized += finite(get(field(row, "sized"), st)).unwrap_or(0.0);
            // The walk sizes only the folders it lists: the sum is whole when every listed one has a size.
            found += match field(row, st) {
                Some(Json::Arr(a)) => a.len() as f64,
                _ => finite(get(field(row, "counts"), st)).unwrap_or(0.0),
            };
        }
    }
    // Measured when every folder is sized, else the mean of the sized times the folders found (src/left-alone.mjs).
    let gb = (sized > 0.0 && found > 0.0).then(|| {
        // `found` is the folders listed: the outside reading is a `du` of those, so a size kept for more folders than
        // the walk lists is scaled down to the listed ones.
        let total = if sized == found {
            bytes
        } else {
            bytes / sized * found
        };
        js_round(total / 1e9 * 100.0) / 100.0
    });
    Ok((missed, gb))
}

/// The app's scorecard window of `ms` ending at `to`, over the Node or the Rust log of `dir` and its status file.
fn scorecard(dir: &Path, node: bool, to: i64, ms: i64) -> Result<Numbers, String> {
    let lines = engine_log(dir, node);
    let status = read_json(&dir.join("status.json"));
    let (from, to) = ((to - ms) as f64, to as f64);
    let Some(mut n) = after_numbers(&lines, from, to) else {
        return Ok([None; 11]);
    };
    let walked = date_parse(get(status.as_ref(), "at"));
    if walked >= from && walked <= to {
        let (missed, gb) = walk_numbers(status.as_ref())?;
        n[MISSED] = Some(missed);
        n[LEFT_ALONE] = gb;
        if !node {
            // Sizes kept for other folders than the listed ones give an estimate over the wrong folders: when the
            // outside sizes cover every listed folder, those are the same folders and the reading stands on them.
            let rows = rows_of(status.as_ref())?;
            if let Some(cached) = cached_left_alone(dir, &rows)? {
                n[LEFT_ALONE] = Some(cached);
            }
        }
    }
    Ok(n)
}

// ---------------------------------------------------------------------------------------------------------------
// The machine.

/// One reading of the engine: `footprint_mb` the physical footprint (the resident size when `footprint` is missing),
/// `window_cpu_sec` the CPU time it used over `window_sec` between two readings a window apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Usage {
    pub rss_mb: f64,
    pub footprint_mb: f64,
    /// The highest footprint the engine has held since it started (what its self line's `peakMb` holds); the footprint
    /// itself when the system does not say.
    pub peak_mb: f64,
    pub window_cpu_sec: f64,
    pub window_sec: f64,
    /// The CPU time the engine used over its whole run and how long it has run: the mean of every minute of its self
    /// lines, a window as long as the app's, where two readings a minute apart give one moment of it. Zero when `ps`
    /// printed none.
    pub life_cpu_sec: f64,
    pub life_sec: f64,
}

/// The machine as `ps` and the file system show it. A test gives an invented one.
pub trait Probes {
    fn path_exists(&self, p: &str) -> bool;
    /// The names of all running programs, by id (the last part of the command); `Err` when `ps` failed.
    fn programs(&self) -> Result<HashMap<u64, String>, String>;
    /// The engine read the way its self line reads itself; `None` when it does not run.
    fn usage(&self, pid: f64) -> Option<Usage>;
    /// The size in kilobytes of each folder (`du -sk`); a folder `du` cannot read is left out.
    fn size_kb(&self, paths: &[String]) -> HashMap<String, f64>;
    /// The id of the Rust engine: the program that holds `rust.lock` open.
    fn engine_pid(&self, dir: &Path) -> Option<f64>;
    /// The clock of the `du` budget, in ms.
    fn now(&self) -> i64;
}

/// What a command printed, and whether it ended well; `None` when it did not start.
struct Ran {
    ok: bool,
    out: String,
}

/// Runs a program with its output read on a side thread, and ends it when it runs past `timeout` (the output so far stays).
fn run_program(bin: &str, args: &[&str], timeout: Duration) -> Option<Ran> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut pipe = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = pipe.read_to_end(&mut out);
        String::from_utf8_lossy(&out).into_owned()
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() < timeout => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let out = reader.join().unwrap_or_default();
    Some(Ran {
        ok: status.is_some_and(|s| s.success()),
        out,
    })
}

/// The `ps` lines `pid comm` as id to the last part of the command.
pub fn parse_programs(out: &str) -> HashMap<u64, String> {
    let mut map = HashMap::new();
    for l in out.split('\n') {
        let t = l.trim_start_matches(js_space);
        let digits = t.bytes().take_while(u8::is_ascii_digit).count();
        let rest = &t[digits..];
        let name = rest.trim_start_matches(js_space);
        if digits == 0 || name.len() == rest.len() || name.chars().any(line_end) {
            continue;
        }
        let id = js_number(&t[..digits]);
        let last = name.rsplit('/').next().unwrap_or("");
        map.insert(id.to_bits(), last.to_string());
    }
    map
}

/// The physical footprint `footprint -p` prints, in MB.
pub fn parse_footprint(out: &str) -> Option<f64> {
    parse_footprint_key(out, "phys_footprint:")
}

/// The highest physical footprint `footprint -p` prints, in MB.
pub fn parse_footprint_peak(out: &str) -> Option<f64> {
    parse_footprint_key(out, "phys_footprint_peak:")
}

fn parse_footprint_key(out: &str, key: &str) -> Option<f64> {
    for (at, _) in out.match_indices(key) {
        let rest = out[at + key.len()..].trim_start_matches(js_space);
        let n = rest
            .bytes()
            .take_while(|b| b.is_ascii_digit() || *b == b'.')
            .count();
        if n == 0 {
            continue;
        }
        let unit = rest[n..].trim_start_matches(js_space);
        let scale = if unit.starts_with("KB") {
            1.0 / 1024.0
        } else if unit.starts_with("MB") {
            1.0
        } else if unit.starts_with("GB") {
            1024.0
        } else {
            continue;
        };
        return Some(js_number(&rest[..n]) * scale);
    }
    None
}

/// The `du -sk` lines `size<tab>path` as path to size.
pub fn parse_du(out: &str) -> HashMap<String, f64> {
    let mut sizes = HashMap::new();
    for l in out.split('\n') {
        let Some((n, p)) = l.split_once('\t') else {
            continue;
        };
        if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) || p.chars().any(line_end) {
            continue;
        }
        sizes.insert(p.to_string(), js_number(n));
    }
    sizes
}

/// The real machine.
pub struct SystemProbes;

/// The longest a walk runs before it stamps its status file: a removal this much before `at` may be its own.
const WALK_SPAN_MS: f64 = 30.0 * 60_000.0;
const PROGRAM_TIMEOUT: Duration = Duration::from_secs(30);
const LSOF_TIMEOUT: Duration = Duration::from_secs(60);

/// The id of the Rust engine in `ps -axo pid=,command=` lines: the program named `swarmjanitor-rs` that was started
/// with `--dir <dir>`.
pub fn engine_pid_from_ps(out: &str, dir: &str) -> Option<f64> {
    let want = format!("--dir {dir}");
    for l in out.split('\n') {
        let t = l.trim_start_matches(js_space);
        let digits = t.bytes().take_while(u8::is_ascii_digit).count();
        let rest = t[digits..].trim_start_matches(js_space);
        let program = rest.split(' ').next().unwrap_or("");
        let named = program.rsplit('/').next() == Some("swarmjanitor-rs");
        let args = rest[program.len()..].trim_start_matches(' ');
        if digits > 0 && named && (args == want || args.starts_with(&format!("{want} "))) {
            return Some(js_number(&t[..digits]));
        }
    }
    None
}

fn ps_once(pid: &str) -> Option<(f64, Option<f64>, Option<f64>)> {
    let r = run_program(
        "ps",
        &["-o", "rss=,cputime=,etime=", "-p", pid],
        PROGRAM_TIMEOUT,
    )?;
    if !r.ok {
        return None;
    }
    let parts = split_ws(js_trim(&r.out));
    let rss = parts.first().map_or(f64::NAN, |s| js_number(s)) / 1024.0;
    Some((
        rss,
        parts.get(1).and_then(|s| seconds(s)),
        parts.get(2).and_then(|s| seconds(s)),
    ))
}

impl Probes for SystemProbes {
    fn path_exists(&self, p: &str) -> bool {
        !p.contains('\0') && Path::new(p).symlink_metadata().is_ok()
    }
    fn programs(&self) -> Result<HashMap<u64, String>, String> {
        match run_program("ps", &["-axo", "pid=,comm="], PROGRAM_TIMEOUT) {
            Some(r) if r.ok => Ok(parse_programs(&r.out)),
            _ => Err("Command failed: ps -axo pid=,comm=".into()),
        }
    }
    fn usage(&self, pid: f64) -> Option<Usage> {
        let id = num_str(pid);
        // A job at the lowest priority can lose one `ps` to a busy machine: each reading gets one more try.
        let (_, first_cpu, _) = ps_once(&id).or_else(|| ps_once(&id))?;
        // Each time is taken when its `ps` has answered, so a slow start of a low-priority job leaves the window true.
        let t0 = Instant::now();
        std::thread::sleep(Duration::from_millis(SELF_WINDOW_MS));
        let (rss_mb, last_cpu, up) = ps_once(&id).or_else(|| ps_once(&id))?;
        let window_sec = t0.elapsed().as_millis() as f64 / 1000.0;
        let seen = run_program("footprint", &["-p", &id], PROGRAM_TIMEOUT).filter(|r| r.ok);
        let footprint_mb = seen
            .as_ref()
            .and_then(|r| parse_footprint(&r.out))
            .unwrap_or(rss_mb);
        let peak_mb = seen
            .as_ref()
            .and_then(|r| parse_footprint_peak(&r.out))
            .unwrap_or(footprint_mb)
            .max(footprint_mb);
        Some(Usage {
            rss_mb,
            footprint_mb,
            peak_mb,
            life_cpu_sec: last_cpu.unwrap_or(0.0),
            life_sec: up.unwrap_or(0.0),
            // A time `ps` did not print counts as 0, as `null - null` does in JavaScript.
            window_cpu_sec: last_cpu.unwrap_or(0.0) - first_cpu.unwrap_or(0.0),
            window_sec,
        })
    }
    fn size_kb(&self, paths: &[String]) -> HashMap<String, f64> {
        let mut args = vec!["-sk"];
        args.extend(paths.iter().map(String::as_str));
        run_program("du", &args, Duration::from_secs(60))
            .map_or_else(HashMap::new, |r| parse_du(&r.out))
    }
    fn engine_pid(&self, dir: &Path) -> Option<f64> {
        let lock = dir.join("rust.lock");
        let lock = lock.to_str()?;
        // A job at the lowest priority can be slow to start a program, so `lsof` gets a long time and one more try.
        for _ in 0..2 {
            let r = run_program(
                "/usr/sbin/lsof",
                &["-n", "-P", "-w", "-t", lock],
                LSOF_TIMEOUT,
            );
            if let Some(r) = r {
                let pid = js_number(r.out.split('\n').next().unwrap_or(""));
                if pid > 0.0 {
                    return Some(pid);
                }
            }
        }
        // `lsof` named no program: the engine is the one program of its name that was given this folder.
        let r = run_program("ps", &["-axo", "pid=,command="], PROGRAM_TIMEOUT)?;
        engine_pid_from_ps(&r.out, dir.to_str()?)
    }
    fn now(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The outside reading.

/// A path of a walk row: its text, and whether it was a string (a value of another type is kept by its text).
#[derive(Clone)]
struct RowPath {
    text: String,
    is_str: bool,
}

/// JavaScript's default sort order: by UTF-16 code units.
fn utf16_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// A key a plain object keeps first: an index (`0` to `2^32 - 2` with no leading zero).
fn index_key(k: &str) -> Option<u64> {
    let n: u64 = k.parse().ok()?;
    (n.to_string() == k && n < u64::from(u32::MAX)).then_some(n)
}

/// A plain object's keys in the order JavaScript gives them: indexes first, then the others as set.
fn object_order(keys: &[String]) -> Vec<String> {
    let mut idx: Vec<(u64, &String)> = keys
        .iter()
        .filter_map(|k| index_key(k).map(|n| (n, k)))
        .collect();
    idx.sort_by_key(|(n, _)| *n);
    let mut out: Vec<String> = idx.into_iter().map(|(_, k)| k.clone()).collect();
    out.extend(keys.iter().filter(|k| index_key(k).is_none()).cloned());
    out
}

/// The size in gigabytes of every folder the last walk left alone, measured with `du` from outside. A run sizes at most
/// `BATCH` folders at a time and stops after `budget_ms`; sizes are kept in `outside-du.json` so the next run goes on.
/// `None` until every folder has a size. A folder inside another listed folder is counted in the outer one only.
pub fn left_alone_gb(
    dir: &Path,
    rows: &[Json],
    probes: &dyn Probes,
    budget_ms: i64,
) -> Result<Option<f64>, String> {
    let refs: Vec<&Json> = rows.iter().collect();
    left_alone_of(dir, &refs, probes, budget_ms)
}

/// The folders the walk lists as left alone, sorted, a folder inside another listed one left out.
fn listed_paths(rows: &[&Json]) -> Result<Vec<RowPath>, String> {
    let mut all: Vec<RowPath> = Vec::new();
    let mut seen: HashSet<Key> = HashSet::new();
    let mut own = 0;
    for r in rows {
        for s in ["kept", "never", "backstop"] {
            for p in field(r, s).map_or(&[][..], Json::arr) {
                own += 1;
                if seen.insert(key_of(Some(p), own)) {
                    all.push(RowPath {
                        text: js_string(Some(p)),
                        is_str: matches!(p, Json::Str(_)),
                    });
                }
            }
        }
    }
    all.sort_by(|a, b| utf16_cmp(&a.text, &b.text));
    let mut paths: Vec<RowPath> = Vec::new();
    for p in all {
        match paths.last() {
            None => paths.push(p),
            Some(_) if !p.is_str => return Err("p.startsWith is not a function".into()),
            Some(last) => {
                if !p.text.starts_with(&format!("{}/", last.text)) {
                    paths.push(p);
                }
            }
        }
    }
    Ok(paths)
}

/// The left-alone size in gigabytes from the sizes `outside-du.json` already holds, when it holds one for every folder
/// the walk lists: the app's reading then covers the same folders as the outside reading. `None` otherwise.
fn cached_left_alone(dir: &Path, rows: &[&Json]) -> Result<Option<f64>, String> {
    let paths = listed_paths(rows)?;
    if paths.is_empty() {
        return Ok(None);
    }
    let Some(old) = read_json(&dir.join(DU_FILE)) else {
        return Ok(None);
    };
    let mut total = 0.0;
    for p in &paths {
        match finite(field(&old, &p.text)) {
            Some(v) if p.is_str => total += v,
            _ => return Ok(None),
        }
    }
    Ok(Some(js_round(total * 1024.0 / 1e7) / 100.0))
}

fn left_alone_of(
    dir: &Path,
    rows: &[&Json],
    probes: &dyn Probes,
    budget_ms: i64,
) -> Result<Option<f64>, String> {
    let paths = listed_paths(rows)?;
    if paths.is_empty() {
        return Ok(None);
    }
    let file = dir.join(DU_FILE);
    let old = read_json(&file);
    let exists = |p: &RowPath| p.is_str && probes.path_exists(&p.text);
    let mut kept: HashMap<String, f64> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut keep = |kept: &mut HashMap<String, f64>, k: &str, v: f64| {
        if kept.insert(k.to_string(), v).is_none() {
            order.push(k.to_string());
        }
    };
    for p in &paths {
        if let Some(v) = finite(old.as_ref().and_then(|o| field(o, &p.text))) {
            if exists(p) {
                keep(&mut kept, &p.text, v);
            }
        }
    }
    let todo: Vec<&RowPath> = paths
        .iter()
        .filter(|p| !kept.contains_key(&p.text))
        .collect();
    let started = probes.now();
    let mut i = 0;
    while i < todo.len() && probes.now() - started < budget_ms {
        let batch = &todo[i..(i + BATCH).min(todo.len())];
        let texts: Vec<String> = batch.iter().map(|p| p.text.clone()).collect();
        let got = probes.size_kb(&texts);
        // A folder that is gone is 0; one `du` could not read stays unsized.
        for p in batch {
            match got.get(&p.text).filter(|_| p.is_str) {
                Some(v) => keep(&mut kept, &p.text, *v),
                None if !exists(p) => keep(&mut kept, &p.text, 0.0),
                None => {}
            }
        }
        i += BATCH;
    }
    let mut text = String::from("{");
    for (n, k) in object_order(&order).iter().enumerate() {
        if n > 0 {
            text.push(',');
        }
        Json::Str(k.clone()).write(&mut text);
        text.push(':');
        let v = kept[k];
        text.push_str(&if v.is_finite() {
            num_str(v)
        } else {
            "null".into()
        });
    }
    text.push_str("}\n");
    // The sizes are measured again next run when this write fails.
    let _ = std::fs::write(&file, text);
    if !paths.iter().all(|p| kept.contains_key(&p.text)) {
        return Ok(None);
    }
    let total = paths.iter().fold(0.0, |n, p| n + kept[&p.text]);
    Ok(Some(js_round(total * 1024.0 / 1e7) / 100.0))
}

/// The spells (memory or CPU) in the raw log that overlap [from, to); two of one kind with start and end within 2
/// seconds are one.
fn spell_count(raw: &[Json], from: f64, to: f64) -> usize {
    let mut n = 0;
    for k in ["memorySpell", "cpuSpell"] {
        let mut found: Vec<(f64, f64)> = raw
            .iter()
            .filter_map(|l| field(l, k).filter(|s| truthy(Some(s))))
            .map(|s| (date_parse(field(s, "start")), date_parse(field(s, "end"))))
            .filter(|(s, e)| *s < to && *e >= from)
            .collect();
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut mine: Vec<(f64, f64)> = Vec::new();
        for s in found {
            if !mine
                .iter()
                .any(|o| (o.0 - s.0).abs() <= 2000.0 && (o.1 - s.1).abs() <= 2000.0)
            {
                mine.push(s);
            }
        }
        n += mine.len();
    }
    n
}

/// `a === b` of two values of different lines: an object or array is never equal to another.
fn strict_eq(a: Option<&Json>, b: Option<&Json>) -> bool {
    match (a, b) {
        (None, None) | (Some(Json::Null), Some(Json::Null)) => true,
        (Some(Json::Bool(x)), Some(Json::Bool(y))) => x == y,
        (Some(Json::Num(x)), Some(Json::Num(y))) => x == y,
        (Some(Json::Str(x)), Some(Json::Str(y))) => x == y,
        _ => false,
    }
}

/// The first 15 UTF-16 units of a name, as `ps` cuts a command name.
fn first_15(s: &str) -> String {
    let units: Vec<u16> = s.encode_utf16().take(15).collect();
    String::from_utf16_lossy(&units)
}

/// The outside reading of each number, from the raw Rust log and the machine.
/// The outside numbers of the window, and how long the engine has run (`None` when it was not read or `ps` gave no run
/// time).
fn outside_numbers(
    dir: &Path,
    from: f64,
    to: f64,
    probes: &dyn Probes,
) -> Result<(Numbers, Option<f64>), String> {
    let all = raw_lines(dir, "rust.log");
    if all.iter().any(|l| matches!(l, Json::Null)) {
        return Err("Cannot read properties of null (reading 'act')".into());
    }
    let raw: Vec<&Json> = all
        .iter()
        .filter(|l| {
            let a = field(l, "act");
            truthy(a)
                && matches!(a, Some(Json::Obj(_) | Json::Arr(_)))
                && truthy(get(a, "done"))
                && (act_is(a, "remove") || act_is(a, "end"))
        })
        .collect();
    let spells = spell_count(&all, from, to);
    let act = |n: usize| field(raw[n], "act");
    let t_of = |n: usize| time_of(raw[n]);
    let in_window: Vec<usize> = (0..raw.len())
        .filter(|&n| {
            let t = t_of(n);
            t >= from && t < to
        })
        .collect();
    let removes: Vec<usize> = in_window
        .iter()
        .copied()
        .filter(|&n| act_is(act(n), "remove"))
        .collect();
    let ends = last_by_key(
        in_window
            .iter()
            .filter(|&&n| act_is(act(n), "end"))
            .map(|&n| (key_of(get(act(n), "target"), n), n)),
    );
    let running = probes.programs()?;
    let id_runs = |n: usize| {
        let t = js_string(get(act(n), "target"));
        match id_and_name(&t, false) {
            Some((id, name)) => running
                .get(&js_number(id).to_bits())
                .is_some_and(|r| *r == first_15(name) || r == name),
            None => false,
        }
    };
    // A program is back when its id runs again under its own name, or the same rule ended a program of that name again
    // within a day.
    let later_ends: Vec<usize> = (0..raw.len()).filter(|&n| act_is(act(n), "end")).collect();
    let back = |a: usize| {
        id_runs(a)
            || later_ends.iter().any(|&b| {
                strict_eq(get(act(b), "rule"), get(act(a), "rule"))
                    && name_of(get(act(b), "target")) == name_of(get(act(a), "target"))
                    && b > a
                    && t_of(b) - t_of(a) <= DAY
            })
    };
    let exists = |v: Option<&Json>| matches!(v, Some(Json::Str(p)) if probes.path_exists(p));
    // A folder is back when the engine removed it again within a day: the app's rule. A folder that is on disk again
    // because a tool made it again is no wrong removal, so both sides leave it right.
    let later_removes: Vec<usize> = (0..raw.len())
        .filter(|&n| act_is(act(n), "remove"))
        .collect();
    let folder_back = |a: usize| {
        later_removes.iter().any(|&b| {
            b > a
                && strict_eq(get(act(b), "target"), get(act(a), "target"))
                && t_of(b) - t_of(a) <= DAY
        })
    };
    let gone_folders: Vec<usize> = removes
        .iter()
        .copied()
        .filter(|&n| !folder_back(n))
        .collect();
    // Stopped is a fact of the machine (the id does not run); stayed gone also asks that no program of that rule and
    // name was ended again.
    let stopped = ends.iter().filter(|&&n| !id_runs(n)).count();
    let gone_ends: Vec<usize> = ends.iter().copied().filter(|&n| !back(n)).collect();
    let total = removes.len() + ends.len();
    let right = gone_folders.len() + gone_ends.len();

    let status = read_json(&dir.join("status.json"));
    let rows: Vec<&Json> = match nullish(get(status.as_ref(), "rows")) {
        None => Vec::new(),
        Some(Json::Arr(a)) => a.iter().collect(),
        Some(_) => return Err("rows.flatMap is not a function".into()),
    };
    let mut listed: Vec<&Json> = Vec::new();
    for r in &rows {
        if matches!(r, Json::Null) {
            return Err("Cannot read properties of null (reading 'clearable')".into());
        }
        match nullish(field(r, "clearable")) {
            None => {}
            Some(Json::Arr(a)) => listed.extend(a.iter()),
            Some(v) => listed.push(v),
        }
    }
    // The walk lists only a part of its clearable folders but counts all of them: the listed ones still on disk, as a
    // share of the listed, apply to the count.
    let counted = rows.iter().fold(0.0, |n, r| {
        n + finite(get(field(r, "counts"), "clearable")).unwrap_or(0.0)
    });
    let at = date_parse(get(status.as_ref(), "at"));
    // A listed folder the engine removed during the walk (it removes as it judges and stamps `at` when it ends) or after
    // it was found by the walk too: it counts with the folders still there, so both sides count the folders the walk
    // found.
    let removed_since: HashSet<&str> = removes
        .iter()
        .filter(|&&n| t_of(n) >= at - WALK_SPAN_MS)
        .filter_map(|&n| match get(act(n), "target") {
            Some(Json::Str(p)) => Some(p.as_str()),
            _ => None,
        })
        .collect();
    let still_there = listed
        .iter()
        .filter(|p| {
            exists(Some(p)) || matches!(p, Json::Str(s) if removed_since.contains(s.as_str()))
        })
        .count();
    let walked = at >= from && at <= to;
    let usage = probes.engine_pid(dir).and_then(|pid| probes.usage(pid));

    let mut n: Numbers = [None; 11];
    n[RIGHT] = Some(right as f64);
    n[WRONG] = Some(total as f64 - right as f64);
    n[MISSED] = if !walked {
        None
    } else if listed.is_empty() {
        // The walk found none and listed none: 0 is the outside reading too. A count with no listed folder cannot be
        // read from outside.
        (counted == 0.0).then_some(0.0)
    } else {
        Some(js_round(
            still_there as f64 / listed.len() as f64 * counted.max(listed.len() as f64),
        ))
    };
    n[LEFT_ALONE] = if walked {
        left_alone_of(dir, &rows, probes, DU_BUDGET_MS)?
    } else {
        None
    };
    n[DISK_FREED] = Some(sum_of(
        gone_folders.iter().map(|&i| get(act(i), "freedBytes")),
    ));
    // The app's memory-used is the median `rssMb` of the engine's own lines in the window, and the outside reading
    // reads the same lines (one engine now, its footprint when it wrote none); its processor-used is the mean of the minute shares over the window, so the outside reading is
    // the share over the engine's whole run (two readings a window apart only when `ps` gave no run time).
    let (lines_mb, _) = {
        let lines = engine_log(dir, false);
        let inside: Vec<usize> = (0..lines.len())
            .filter(|&i| {
                let t = time_of(&lines[i]);
                t >= from && t < to
            })
            .collect();
        own_usage(&lines, &inside)
    };
    n[MEMORY_USED] = lines_mb.or_else(|| usage.map(|u| js_round(u.footprint_mb)));
    n[PROCESSOR_USED] = usage.and_then(|u| {
        let (cpu, sec) = if u.life_sec > 0.0 {
            (u.life_cpu_sec, u.life_sec)
        } else {
            (u.window_cpu_sec, u.window_sec)
        };
        (sec > 0.0).then(|| js_round(cpu / sec * 10_000.0) / 100.0)
    });
    n[MEMORY_CLEARED] = Some(sum_of(gone_ends.iter().map(|&i| get(act(i), "freedMb"))));
    n[PROGRAMS_STOPPED] = Some(stopped as f64);
    n[PROCESSOR_RECOVERED] =
        Some(js_round(sum_of(gone_ends.iter().map(|&i| get(act(i), "freedCpuPct"))) * 10.0) / 10.0);
    n[HOT_TIMES] = Some(spells as f64);
    // `ps` is read after the window of `window_sec` that follows `now`, so the run time it gives is of that later
    // moment: the engine's start is `now` less the run time of `now`, and the window is taken off.
    Ok((
        n,
        usage
            .map(|u| u.life_sec - u.window_sec.max(0.0))
            .filter(|&s| s > 0.0),
    ))
}

// ---------------------------------------------------------------------------------------------------------------
// The lines.

/// One `outside` line.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub case: &'static str,
    pub ok: bool,
    pub reason: String,
    pub node: Option<f64>,
    pub rust: Option<f64>,
    pub outside: Option<f64>,
}

fn json_num(v: Option<f64>) -> String {
    match v {
        Some(n) if n.is_finite() => num_str(n),
        _ => "null".into(),
    }
}

impl Line {
    /// The line as `results.jsonl` holds it, newline included.
    pub fn render(&self, now_ms: i64) -> String {
        let mut out = format!(
            "{{\"at\":\"{}\",\"check\":\"outside\",\"engine\":\"rust\",\"case\":\"{}\",\"ok\":{},\"reason\":",
            iso(now_ms),
            self.case,
            self.ok
        );
        Json::Str(self.reason.clone()).write(&mut out);
        out.push_str(&format!(
            ",\"node\":{},\"rust\":{},\"outside\":{}}}\n",
            json_num(self.node),
            json_num(self.rust),
            json_num(self.outside)
        ));
        out
    }
}

/// Whether the Rust value agrees with the outside value: exactly for a count or a sum, within the band for a reading.
pub fn same(a: Option<f64>, b: Option<f64>, case: &str) -> bool {
    let (Some(a), Some(b)) = (a, b) else {
        return false;
    };
    let room = match band(case) {
        Some((abs, rel)) => abs.max(rel * b.abs()),
        None => 1e-6 * b.abs().max(1.0),
    };
    (a - b).abs() <= room
}

/// Why a line is true or false: `same`, or which side is empty, or the three values.
pub fn outside_reason(
    rust: Option<f64>,
    outside: Option<f64>,
    node: Option<f64>,
    ok: bool,
) -> String {
    if ok {
        return "same".into();
    }
    match (rust, outside) {
        (None, None) => "both empty".into(),
        (None, _) => "rust empty".into(),
        (_, None) => "outside empty".into(),
        (Some(r), Some(o)) => format!(
            "differ rust={} outside={} node={}",
            num_str(r),
            num_str(o),
            node.map_or("empty".into(), num_str)
        ),
    }
}

/// The window name of `hours`, as the scorecard names it.
fn window_ms(hours: f64) -> Option<i64> {
    [6.0, 24.0, 168.0, 720.0]
        .contains(&hours)
        .then_some(hours as i64 * 3_600_000)
}

/// Measures the 11 numbers for the last `hours` and, with `write`, adds one `outside` line for each to `results.jsonl`.
/// `Err` holds the message the Node check throws.
pub fn outside_check(
    dir: &Path,
    hours: f64,
    now_ms: i64,
    probes: &dyn Probes,
    write: bool,
) -> Result<Vec<Line>, String> {
    let ms = window_ms(hours).ok_or(HOURS_ERROR)?;
    let to = now_ms.div_euclid(MIN) * MIN;
    let node = scorecard(dir, true, to, ms)?;
    let mut rust = scorecard(dir, false, to, ms)?;
    let (outside, ran_sec) = outside_numbers(dir, (to - ms) as f64, to as f64, probes)?;
    // The outside reading is of the engine that runs now: its highest footprint and its share are of its own run. After
    // a restart inside the window the app's lines of the engine before it are not part of that reading, so the app's
    // two numbers are taken from the lines since the engine started.
    if let Some(ran) = ran_sec.filter(|&r| r * 1000.0 < ms as f64) {
        let since = (now_ms as f64 - ran * 1000.0).max((to - ms) as f64);
        let lines = engine_log(dir, false);
        let inside: Vec<usize> = (0..lines.len())
            .filter(|&i| {
                let t = time_of(&lines[i]);
                t >= since && t < to as f64
            })
            .collect();
        let (mb, cpu) = own_usage(&lines, &inside);
        if mb.is_some() {
            // The outside reading is the share over the engine's whole run. A self line holds the share since the line
            // before it (the first, since the start), and the engine writes none during a long walk, so a plain mean of
            // the lines gives the busy start the weight of one minute. Each line counts for the time it covers.
            rust[PROCESSOR_USED] = timed_cpu(&lines, &inside, since).or(cpu);
        } else {
            // No line of the engine that runs now: a reading from before the restart is another engine's. Both sides
            // read the running engine.
            rust[PROCESSOR_USED] = outside[PROCESSOR_USED];
        }
    }
    // The app's left-alone is the outside sizes when they cover every listed folder. The outside reading above has just
    // sized the folders new to the list, so the app's number is read after it, from the same sizes.
    let status = read_json(&dir.join("status.json"));
    let walked_at = date_parse(get(status.as_ref(), "at"));
    if walked_at >= (to - ms) as f64 && walked_at <= to as f64 {
        let rows = rows_of(status.as_ref())?;
        if let Some(cached) = cached_left_alone(dir, &rows)? {
            rust[LEFT_ALONE] = Some(cached);
        }
    }
    // A walk that did not finish inside the window leaves `missed` and `left-alone` empty on both sides: there is no
    // reading to disagree about. The line says so; one empty side alone stays false.
    let status_at = date_parse(get(read_json(&dir.join("status.json")).as_ref(), "at"));
    let no_walk =
        status_at.is_finite() && !(status_at >= (to - ms) as f64 && status_at <= to as f64);
    let lines: Vec<Line> = CASES
        .iter()
        .enumerate()
        .map(|(i, case)| {
            let none = no_walk
                && (i == MISSED || i == LEFT_ALONE)
                && rust[i].is_none()
                && outside[i].is_none();
            let ok = none || same(rust[i], outside[i], case);
            Line {
                case,
                ok,
                reason: if none {
                    "no walk in window".into()
                } else {
                    outside_reason(rust[i], outside[i], node[i], ok)
                },
                node: node[i],
                rust: rust[i],
                outside: outside[i],
            }
        })
        .collect();
    if write {
        let _ = std::fs::create_dir_all(dir);
        for l in &lines {
            append_line(dir, &l.render(now_ms));
        }
    }
    Ok(lines)
}

/// What a scheduled run did.
#[derive(Clone, Debug, PartialEq)]
pub enum Scheduled {
    /// Another run holds a lock younger than MAX_RUN_MS.
    Skipped,
    Done(Vec<Line>),
    Failed(String),
}

impl Scheduled {
    /// The one line the scheduled program prints.
    pub fn render(&self, now_ms: i64) -> String {
        let head = format!("{{\"at\":\"{}\",\"status\":", iso(now_ms));
        match self {
            Scheduled::Skipped => format!("{head}\"skipped\"}}\n"),
            Scheduled::Done(lines) => format!(
                "{head}\"done\",\"lines\":{},\"ok\":{}}}\n",
                lines.len(),
                lines.iter().filter(|l| l.ok).count()
            ),
            Scheduled::Failed(e) => {
                let mut out = format!("{head}\"failed\",\"error\":");
                Json::Str(e.clone()).write(&mut out);
                out.push_str("}\n");
                out
            }
        }
    }
}

fn open_error(e: &std::io::Error, path: &Path) -> String {
    let what = match e.kind() {
        std::io::ErrorKind::NotFound => "ENOENT: no such file or directory".to_string(),
        std::io::ErrorKind::PermissionDenied => "EACCES: permission denied".to_string(),
        _ => e.to_string(),
    };
    format!("{what}, open '{}'", path.display())
}

/// The scheduled run (`ops/outside-check.mjs`, `scheduled`): skipped under a fresh lock, failed when the check failed,
/// else done. The lock holds the start time and goes when the run ends.
pub fn scheduled(dir: &Path, hours: f64, now_ms: i64, probes: &dyn Probes) -> Scheduled {
    let lock = dir.join(LOCK_FILE);
    if let Ok(text) = std::fs::read_to_string(&lock) {
        let held = js_number(&text);
        if (now_ms as f64 - held) < MAX_RUN_MS as f64 {
            return Scheduled::Skipped;
        }
    }
    let result = match std::fs::write(&lock, now_ms.to_string()) {
        Err(e) => Scheduled::Failed(open_error(&e, &lock)),
        Ok(()) => match outside_check(dir, hours, now_ms, probes, true) {
            Ok(lines) => Scheduled::Done(lines),
            Err(e) => Scheduled::Failed(e),
        },
    };
    let _ = std::fs::remove_file(&lock);
    result
}

/// `--name value` of the Node CLI: `Some(None)` when the flag is last.
fn arg<'a>(args: &'a [String], name: &str) -> Option<Option<&'a str>> {
    let i = args.iter().position(|a| a == &format!("--{name}"))?;
    Some(args.get(i + 1).map(String::as_str))
}

/// `Number(arg("hours", 24))`.
fn hours_of(args: &[String]) -> f64 {
    match arg(args, "hours") {
        None => 24.0,
        Some(None) => f64::NAN,
        Some(Some(v)) => js_number(v),
    }
}

/// The whole job of `node ops/outside-check.mjs [--hours <n>] [--no-write] [--scheduled]` over the settings folder
/// `dir`: the written lines, each ending in a newline (none when the check failed). With `--scheduled`, the one status
/// line the scheduled program prints.
pub fn run(dir: &Path, now_ms: i64, args: &[String]) -> Vec<String> {
    let hours = hours_of(args);
    if args.iter().any(|a| a == "--scheduled") {
        return vec![scheduled(dir, hours, now_ms, &SystemProbes).render(now_ms)];
    }
    let write = !args.iter().any(|a| a == "--no-write");
    match outside_check(dir, hours, now_ms, &SystemProbes, write) {
        Ok(lines) => lines.iter().map(|l| l.render(now_ms)).collect(),
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::path::PathBuf;

    // The cases of test/outside-check.test.mjs, on a recorded Rust log and an invented machine.
    const NOW: i64 = 1_798_113_600_000; // 2026-12-24T12:00:00Z
    const H: i64 = 3_600_000;

    struct Fake {
        exists: fn(&str) -> bool,
        programs: Vec<(u64, &'static str)>,
        usage: Option<Usage>,
        pid: Option<f64>,
        size: fn(&str) -> f64,
        asked: RefCell<Vec<Vec<String>>>,
        clock: RefCell<Vec<i64>>,
    }

    fn fake() -> Fake {
        Fake {
            exists: |p| p == "/t/again",
            programs: vec![(13, "beta"), (99, "other")],
            usage: Some(Usage {
                rss_mb: 90.0,
                footprint_mb: 42.0,
                peak_mb: 42.0,
                window_cpu_sec: 6.0,
                window_sec: 60.0,
                life_cpu_sec: 0.0,
                life_sec: 0.0,
            }),
            pid: Some(7.0),
            size: |_| 1_000_000.0,
            asked: RefCell::new(Vec::new()),
            clock: RefCell::new(Vec::new()),
        }
    }

    impl Probes for Fake {
        fn path_exists(&self, p: &str) -> bool {
            (self.exists)(p)
        }
        fn programs(&self) -> Result<HashMap<u64, String>, String> {
            Ok(self
                .programs
                .iter()
                .map(|(id, n)| ((*id as f64).to_bits(), n.to_string()))
                .collect())
        }
        fn usage(&self, _pid: f64) -> Option<Usage> {
            self.usage
        }
        fn size_kb(&self, paths: &[String]) -> HashMap<String, f64> {
            self.asked.borrow_mut().push(paths.to_vec());
            paths.iter().map(|p| (p.clone(), (self.size)(p))).collect()
        }
        fn engine_pid(&self, _dir: &Path) -> Option<f64> {
            self.pid
        }
        fn now(&self) -> i64 {
            let mut c = self.clock.borrow_mut();
            if c.is_empty() {
                20
            } else {
                c.remove(0)
            }
        }
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("chk-outside-unit-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn act(h: i64, a: &str) -> String {
        format!(
            "{{\"at\":\"{}\",\"act\":{{\"done\":true,{a}}}}}",
            iso(NOW - h * H)
        )
    }

    fn act_at(at_ms: i64, a: &str) -> String {
        format!(
            "{{\"at\":\"{}\",\"act\":{{\"done\":true,{a}}}}}",
            iso(at_ms)
        )
    }

    fn write_lines(dir: &Path, f: &str, lines: &[String]) {
        std::fs::write(dir.join(f), lines.join("\n") + "\n").unwrap();
    }

    fn add_lines(dir: &Path, f: &str, lines: &[String]) {
        let mut text = std::fs::read_to_string(dir.join(f)).unwrap_or_default();
        text.push_str(&(lines.join("\n") + "\n"));
        std::fs::write(dir.join(f), text).unwrap();
    }

    fn setup(tag: &str) -> PathBuf {
        let dir = scratch(tag);
        write_lines(
            &dir,
            "rust.log",
            &[
                format!("{{\"at\":\"{}\",\"engine\":\"rust\",\"event\":\"events\"}}", iso(NOW - 40 * 24 * H)),
                act(2, "\"act\":\"end\",\"subject\":\"process\",\"rule\":\"orphan\",\"target\":\"11 (alpha)\",\"freedMb\":100"),
                act(2, "\"act\":\"end\",\"subject\":\"process\",\"rule\":\"orphan\",\"target\":\"12 (alpha)\",\"freedMb\":50"),
                act(2, "\"act\":\"end\",\"subject\":\"process\",\"rule\":\"orphan\",\"target\":\"13 (beta)\",\"freedMb\":10"),
                act(1, "\"act\":\"remove\",\"subject\":\"folder\",\"rule\":\"temp\",\"target\":\"/t/gone\",\"freedBytes\":1000"),
                act(1, "\"act\":\"remove\",\"subject\":\"folder\",\"rule\":\"temp\",\"target\":\"/t/again\",\"freedBytes\":500"),
            ],
        );
        write_lines(
            &dir,
            "engine.log",
            &[format!(
                "{{\"at\":\"{}\",\"start\":true}}",
                iso(NOW - 40 * 24 * H)
            )],
        );
        dir
    }

    fn by<'a>(lines: &'a [Line], case: &str) -> &'a Line {
        lines.iter().find(|l| l.case == case).unwrap()
    }

    fn check(dir: &Path, probes: &dyn Probes) -> Vec<Line> {
        outside_check(dir, 24.0, NOW, probes, false).unwrap()
    }

    #[test]
    fn each_number_has_a_node_rust_and_outside_value_and_a_reason() {
        let dir = setup("each");
        let r = check(&dir, &fake());
        assert_eq!(r.len(), 11);
        assert_eq!(by(&r, "programs-stopped").outside, Some(2.0));
        assert_eq!(by(&r, "programs-stopped").rust, Some(3.0));
        assert!(!by(&r, "programs-stopped").ok);
        // Program 11 is ended again as 12 under the same rule and name (a return by the rule); 13 runs again by id.
        // Folder /t/again is on disk, but the engine did not remove it again: a tool made it again, so it stays right.
        assert_eq!(by(&r, "right").outside, Some(3.0));
        assert_eq!(by(&r, "wrong").outside, Some(2.0));
        assert_eq!(by(&r, "disk-freed").outside, Some(1500.0));
        assert_eq!(by(&r, "memory-cleared").outside, Some(50.0));
        assert_eq!(by(&r, "memory-used").outside, Some(42.0));
        assert_eq!(by(&r, "processor-used").outside, Some(10.0));
        assert_eq!(by(&r, "memory-used").reason, "rust empty");
        assert_eq!(by(&r, "left-alone").reason, "both empty");
        assert_eq!(by(&r, "missed").outside, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_line_the_rust_value_agrees_with_is_true_and_says_same() {
        let dir = setup("agree");
        let probes = Fake {
            exists: |_| false,
            programs: Vec::new(),
            ..fake()
        };
        let r = check(&dir, &probes);
        let l = by(&r, "programs-stopped");
        assert_eq!((l.ok, l.reason.as_str()), (true, "same"));
        assert_eq!(by(&r, "disk-freed").outside, Some(1500.0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_lines_go_to_results_as_check_outside_engine_rust() {
        let dir = setup("write");
        outside_check(&dir, 24.0, NOW, &fake(), true).unwrap();
        let text = std::fs::read_to_string(dir.join("results.jsonl")).unwrap();
        let lines: Vec<Json> = text.lines().filter_map(parse).collect();
        assert_eq!(lines.len(), 11);
        for l in &lines {
            assert!(is_str(field(l, "check"), "outside") && is_str(field(l, "engine"), "rust"));
            assert!(matches!(field(l, "ok"), Some(Json::Bool(_))));
            assert!(matches!(field(l, "reason"), Some(Json::Str(_))));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hours_accepts_only_the_scorecard_windows() {
        let dir = setup("hours");
        assert_eq!(
            outside_check(&dir, 5.0, NOW, &fake(), false),
            Err(HOURS_ERROR.to_string())
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_ps_times_and_the_reasons_read_as_written() {
        assert_eq!(seconds("96:25.09"), Some(5785.09));
        assert_eq!(seconds("10:16:19"), Some(36979.0));
        assert_eq!(seconds("1-02:00:00"), Some(93600.0));
        assert_eq!(seconds("junk"), None);
        assert_eq!(
            outside_reason(Some(1.0), Some(2.0), Some(3.0), false),
            "differ rust=1 outside=2 node=3"
        );
        assert_eq!(
            outside_reason(Some(1.0), None, Some(3.0), false),
            "outside empty"
        );
        assert_eq!(
            outside_reason(Some(1.5), Some(2.0), None, false),
            "differ rust=1.5 outside=2 node=empty"
        );
    }

    fn self_line(minutes: i64, rss: f64, peak: f64, cpu: f64) -> String {
        format!(
            "{{\"at\":\"{}\",\"engine\":\"rust\",\"self\":{{\"rssMb\":{},\"peakMb\":{},\"cpuPct\":{}}}}}",
            iso(NOW - minutes * 60_000),
            num_str(rss),
            num_str(peak),
            num_str(cpu)
        )
    }

    #[test]
    fn memory_and_processor_agree_within_a_band_of_a_moving_reading_a_count_does_not() {
        let dir = setup("moving");
        add_lines(
            &dir,
            "rust.log",
            &[
                self_line(30, 43.0, 44.0, 9.5),
                self_line(20, 43.0, 44.0, 10.1),
            ],
        );
        let r = check(&dir, &fake());
        assert_eq!(by(&r, "memory-used").rust, Some(43.0));
        assert!(by(&r, "memory-used").ok);
        assert!(by(&r, "processor-used").ok);
        assert!(!by(&r, "programs-stopped").ok);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn full_setup(tag: &str) -> PathBuf {
        let dir = scratch(tag);
        let spell = |kind: &str, at: i64, start: i64, end: i64| {
            format!(
                "{{\"at\":\"{}\",\"{kind}\":{{\"start\":\"{}\",\"end\":\"{}\"}}}}",
                iso(at),
                iso(start),
                iso(end)
            )
        };
        write_lines(
            &dir,
            "rust.log",
            &[
                format!("{{\"at\":\"{}\",\"engine\":\"rust\",\"event\":\"events\"}}", iso(NOW - 40 * 24 * H)),
                act(2, "\"act\":\"end\",\"subject\":\"process\",\"rule\":\"orphan\",\"target\":\"11 (alpha)\",\"freedMb\":100,\"freedCpuPct\":12.5"),
                act(1, "\"act\":\"remove\",\"subject\":\"folder\",\"rule\":\"temp\",\"target\":\"/t/gone\",\"freedBytes\":1000"),
                spell("memorySpell", NOW - 3 * H, NOW - 3 * H, NOW - 3 * H + 60_000),
                spell("memorySpell", NOW - 3 * H, NOW - 3 * H + 1000, NOW - 3 * H + 60_500),
                spell("cpuSpell", NOW - 2 * H, NOW - 2 * H, NOW - 2 * H + 60_000),
                self_line(30, 41.0, 42.0, 10.0),
            ],
        );
        write_lines(
            &dir,
            "engine.log",
            &[format!(
                "{{\"at\":\"{}\",\"start\":true}}",
                iso(NOW - 40 * 24 * H)
            )],
        );
        std::fs::write(
            dir.join("status.json"),
            format!(
                "{{\"at\":\"{}\",\"rows\":[{{\"agent\":\"a\",\"session\":\"s\",\"kind\":\"k\",\"counts\":{{\"clearable\":100,\"kept\":2,\"never\":0,\"backstop\":0}},\"bytes\":{{\"kept\":3000000000}},\"sized\":{{\"kept\":2}},\"clearable\":[\"/c/1\",\"/c/2\",\"/c/3\",\"/c/4\"],\"kept\":[\"/k/1\",\"/k/2\"]}}]}}",
                iso(NOW - 10 * 60_000)
            ),
        )
        .unwrap();
        dir
    }

    fn machine() -> Fake {
        Fake {
            exists: |p| p != "/t/gone",
            programs: Vec::new(),
            size: |p| {
                if p == "/k/1" {
                    2_000_000.0
                } else {
                    1_000_000.0
                }
            },
            ..fake()
        }
    }

    #[test]
    fn all_11_numbers_have_a_value_on_both_sides_and_agree() {
        let dir = full_setup("all");
        let r = check(&dir, &machine());
        assert_eq!(r.iter().map(|l| l.case).collect::<Vec<_>>(), CASES);
        for l in &r {
            assert!(l.rust.is_some() && l.outside.is_some(), "{l:?}");
        }
        // The 4 listed folders are all there, so the walk's whole count of 100 stands.
        assert_eq!(by(&r, "missed").outside, Some(100.0));
        assert_eq!(by(&r, "missed").rust, Some(100.0));
        assert_eq!(by(&r, "left-alone").outside, Some(3.07));
        assert_eq!(by(&r, "processor-recovered").outside, Some(12.5));
        assert_eq!(by(&r, "hot-times").outside, Some(2.0));
        assert_eq!(by(&r, "hot-times").rust, Some(2.0));
        assert!(by(&r, "memory-used").ok);
        assert!(by(&r, "processor-recovered").ok);
        assert!(by(&r, "hot-times").ok);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missed_scales_the_listed_folders_still_on_disk_to_the_walks_count() {
        let dir = full_setup("missed");
        let probes = Fake {
            exists: |p| !["/t/gone", "/c/1", "/c/2"].contains(&p),
            ..machine()
        };
        let r = check(&dir, &probes);
        assert_eq!(by(&r, "missed").outside, Some(50.0));
        assert!(!by(&r, "missed").ok);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn left_alone_is_sized_in_batches_over_several_runs_and_is_empty_until_every_folder_has_a_size()
    {
        let dir = scratch("du");
        let mut kept: Vec<Json> = (0..29).map(|i| Json::Str(format!("/k/{i:02}"))).collect();
        kept.reverse();
        let rows = [Json::Obj(vec![
            ("kept".into(), Json::Arr(kept)),
            (
                "never".into(),
                Json::Arr(vec![Json::Str("/k/00/in".into()), Json::Str("/n/1".into())]),
            ),
        ])];
        let probes = Fake {
            exists: |_| true,
            ..fake()
        };
        // A budget of 0 sizes nothing; a clock that runs past the budget after one batch of 25 stops there.
        assert_eq!(left_alone_gb(&dir, &rows, &probes, 0), Ok(None));
        assert_eq!(probes.asked.borrow().len(), 0);
        // The clock reads 0 at the start and at the first batch, then 20 (over the budget of 10).
        *probes.clock.borrow_mut() = vec![0, 0, 20];
        assert_eq!(left_alone_gb(&dir, &rows, &probes, 10), Ok(None));
        assert_eq!(probes.asked.borrow().len(), 1);
        // The nested /k/00/in is inside /k/00 and left out; the first batch holds 25 of the 30 folders.
        assert_eq!(probes.asked.borrow()[0].len(), 25);
        assert!(!probes.asked.borrow()[0].contains(&"/k/00/in".to_string()));
        assert!(dir.join(DU_FILE).exists());
        *probes.clock.borrow_mut() = vec![0, 0, 0];
        assert_eq!(
            left_alone_gb(&dir, &rows, &probes, DU_BUDGET_MS),
            Ok(Some(30.72))
        );
        assert_eq!(
            probes.asked.borrow().len(),
            2,
            "the next run sizes only the 5 left"
        );
        assert_eq!(probes.asked.borrow()[1].len(), 5);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn memory_used_is_the_footprint_and_processor_used_the_window_share() {
        let dir = setup("odd");
        let probes = Fake {
            usage: Some(Usage {
                rss_mb: 300.0,
                footprint_mb: 55.0,
                peak_mb: 55.0,
                window_cpu_sec: 3.0,
                window_sec: 60.0,
                life_cpu_sec: 0.0,
                life_sec: 0.0,
            }),
            ..fake()
        };
        let r = check(&dir, &probes);
        assert_eq!(by(&r, "memory-used").outside, Some(55.0));
        assert_eq!(by(&r, "processor-used").outside, Some(5.0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn memory_and_processor_are_ok_inside_the_band_and_not_ok_past_it() {
        let dir = setup("band");
        add_lines(&dir, "rust.log", &[self_line(20, 43.0, 43.0, 10.2)]);
        let near = check(&dir, &fake());
        assert!(by(&near, "memory-used").ok);
        assert!(by(&near, "processor-used").ok);
        add_lines(&dir, "rust.log", &[self_line(20, 90.0, 90.0, 30.0)]);
        let far = check(&dir, &fake());
        // Both sides read the same lines, so memory agrees whatever they hold; processor reads the engine's run.
        assert!(by(&far, "memory-used").ok);
        assert_eq!(
            by(&far, "memory-used").rust,
            by(&far, "memory-used").outside
        );
        assert!(!by(&far, "processor-used").ok);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_bands_of_memory_used_and_processor_used_are_not_loosened() {
        assert_eq!(band("memory-used"), Some((2.0, 0.25)));
        assert_eq!(band("processor-used"), Some((0.5, 0.5)));
    }

    #[test]
    fn a_status_file_in_the_rust_writers_format_gives_missed_and_left_alone_on_both_sides() {
        let dir = full_setup("rustfmt");
        let bytes = "{\"clearable\":0,\"backstop\":0,\"never\":0,\"kept\":3072000000}";
        let sized = "{\"clearable\":0,\"backstop\":0,\"never\":0,\"kept\":2}";
        let text = format!("{{\"at\":\"{}\",\"rows\":[{{\"agent\":null,\"session\":null,\"kind\":\"session-scratch\",\"counts\":{{\"clearable\":3,\"backstop\":0,\"never\":0,\"kept\":2}},\"alive\":1,\"bytes\":{bytes},\"sized\":{sized},\"clearable\":[\"/c/1\",\"/c/2\",\"/c/3\"],\"backstop\":[],\"never\":[],\"kept\":[\"/k/1\",\"/k/2\"],\"reasons\":[],\"why\":{{\"clearable\":[null,null,null],\"backstop\":[],\"never\":[],\"kept\":[null,null]}}}}]}}\n", iso(NOW - 10 * 60_000));
        std::fs::write(dir.join("status.json"), text).unwrap();
        let r = check(&dir, &machine());
        assert_eq!(by(&r, "missed").rust, Some(3.0));
        assert_eq!(by(&r, "missed").outside, Some(3.0));
        assert_eq!(by(&r, "left-alone").outside, Some(3.07));
        assert_eq!(by(&r, "left-alone").rust, Some(3.07));
        assert!(by(&r, "left-alone").ok);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn status_text(
        at_min: i64,
        clearable: &str,
        counts_clear: u32,
        kept: &str,
        counts_kept: u32,
        sized_kept: u32,
        bytes_kept: u64,
    ) -> String {
        format!("{{\"at\":\"{}\",\"rows\":[{{\"agent\":null,\"session\":null,\"kind\":\"temp-entries\",\"counts\":{{\"clearable\":{counts_clear},\"backstop\":0,\"never\":0,\"kept\":{counts_kept}}},\"alive\":0,\"bytes\":{{\"clearable\":0,\"backstop\":0,\"never\":0,\"kept\":{bytes_kept}}},\"sized\":{{\"clearable\":0,\"backstop\":0,\"never\":0,\"kept\":{sized_kept}}},\"clearable\":{clearable},\"backstop\":[],\"never\":[],\"kept\":{kept},\"reasons\":[],\"why\":{{}}}}]}}\n", iso(NOW - at_min * 60_000))
    }

    #[test]
    fn missed_and_left_alone_agree_as_empty_when_no_walk_finished_in_the_window() {
        let dir = full_setup("nowalk");
        let text = status_text(30 * 60, "[\"/c/1\"]", 5, "[\"/k/1\"]", 5, 1, 1_000_000);
        std::fs::write(dir.join("status.json"), text).unwrap();
        let r = check(&dir, &machine());
        for c in ["missed", "left-alone"] {
            let l = by(&r, c);
            assert!(l.rust.is_none() && l.outside.is_none(), "{l:?}");
            assert!(l.ok, "{l:?}");
            assert_eq!(l.reason, "no walk in window");
        }
        // No status file at all is not a walk that ran late: it stays false.
        std::fs::remove_file(dir.join("status.json")).unwrap();
        let r = check(&dir, &machine());
        assert!(!by(&r, "missed").ok && !by(&r, "left-alone").ok);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn left_alone_has_a_value_on_both_sides_when_the_walk_lists_fewer_folders_than_it_counts() {
        // The walk counts 50,000 kept folders, lists 2 and sizes the 2 it lists: both sides read those 2.
        let dir = full_setup("leftlist");
        let text = status_text(10, "[]", 0, "[\"/k/1\",\"/k/2\"]", 50_000, 2, 3_072_000_000);
        std::fs::write(dir.join("status.json"), text).unwrap();
        let r = check(&dir, &machine());
        assert_eq!(by(&r, "left-alone").rust, Some(3.07));
        assert_eq!(by(&r, "left-alone").outside, Some(3.07));
        assert!(by(&r, "left-alone").ok);
        // One of the 2 listed folders sized: the app's reading is an estimate, the mean of the sized times the 2 found.
        let text = status_text(10, "[]", 0, "[\"/k/1\",\"/k/2\"]", 50_000, 1, 2_048_000_000);
        std::fs::write(dir.join("status.json"), text).unwrap();
        // With no outside size for the listed folders yet the estimate stands.
        std::fs::remove_file(dir.join(DU_FILE)).unwrap();
        let r = check(
            &dir,
            &Fake {
                size: |_| f64::NAN,
                ..machine()
            },
        );
        assert_eq!(by(&r, "left-alone").rust, Some(4.1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn left_alone_reads_the_listed_folders_on_both_sides_when_sizes_cover_all_counted() {
        // The walk lists 3 kept folders, counts 30 and sizes all 30 (about 1.4 GB each): both sides read the 3 listed.
        let dir = full_setup("leftcounted");
        let text = status_text(
            10,
            "[]",
            0,
            "[\"/k/1\",\"/k/2\",\"/k/3\"]",
            30,
            30,
            40_960_000_000,
        );
        std::fs::write(dir.join("status.json"), text).unwrap();
        let r = check(&dir, &machine());
        let (rust, outside) = (by(&r, "left-alone").rust, by(&r, "left-alone").outside);
        assert_eq!(rust, Some(4.1));
        assert_eq!(outside, Some(4.1));
        assert!(by(&r, "left-alone").ok);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn left_alone_reads_the_sized_listed_folders_not_a_mean_over_the_counted_ones() {
        // The status file counts 63,553 kept folders, sizes 3 (0.31 GB) and lists 2; the outside sizes cover the 2.
        let dir = full_setup("leftcache");
        let text = status_text(10, "[]", 0, "[\"/k/1\",\"/k/2\"]", 63_553, 3, 310_000_000);
        std::fs::write(dir.join("status.json"), text).unwrap();
        std::fs::write(dir.join(DU_FILE), "{\"/k/1\":2000000,\"/k/2\":1000000}\n").unwrap();
        let r = check(&dir, &machine());
        let (rust, outside) = (by(&r, "left-alone").rust, by(&r, "left-alone").outside);
        assert_eq!(outside, Some(3.07));
        assert_eq!(rust, outside);
        assert!(by(&r, "left-alone").ok);
        // A cache over other folders gives no total for the listed ones: it is not read as their size.
        std::fs::write(dir.join(DU_FILE), "{\"/o/1\":900000000}\n").unwrap();
        let r = check(&dir, &machine());
        assert_ne!(by(&r, "left-alone").rust, Some(900_000_000.0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_restart_with_no_line_since_gives_the_same_memory_and_processor_on_both_sides() {
        let dir = setup("nopassrestart");
        add_lines(&dir, "rust.log", &[self_line(300, 151.0, 151.5, 5.27)]);
        let probes = Fake {
            usage: Some(Usage {
                rss_mb: 60.0,
                footprint_mb: 51.0,
                peak_mb: 51.0,
                window_cpu_sec: 0.0,
                window_sec: 0.0,
                life_cpu_sec: 40.0,
                life_sec: 3600.0,
            }),
            ..fake()
        };
        let r = check(&dir, &probes);
        // The one line in the window is the median on both sides, whatever the engine holds now.
        assert_eq!(by(&r, "memory-used").outside, Some(151.0));
        assert_eq!(by(&r, "memory-used").rust, Some(151.0));
        assert_eq!(
            by(&r, "processor-used").rust,
            by(&r, "processor-used").outside
        );
        assert!(by(&r, "memory-used").ok && by(&r, "processor-used").ok);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missed_counts_a_listed_folder_the_engine_removed_after_the_walk_as_a_folder_the_walk_found()
    {
        // The walk found 166 and listed 4; 2 of the 4 were removed after the walk, 1 more went by other means.
        let dir = full_setup("missedsince");
        add_lines(
            &dir,
            "rust.log",
            &[
                act_at(NOW - 5 * 60_000, "\"act\":\"remove\",\"subject\":\"folder\",\"rule\":\"temp\",\"target\":\"/c/1\",\"freedBytes\":1"),
                act_at(NOW - 4 * 60_000, "\"act\":\"remove\",\"subject\":\"folder\",\"rule\":\"temp\",\"target\":\"/c/2\",\"freedBytes\":1"),
            ],
        );
        let text = status_text(
            10,
            "[\"/c/1\",\"/c/2\",\"/c/3\",\"/c/4\"]",
            166,
            "[]",
            0,
            0,
            0,
        );
        std::fs::write(dir.join("status.json"), text).unwrap();
        let probes = Fake {
            exists: |p| p == "/c/3",
            ..machine()
        };
        let r = check(&dir, &probes);
        // 3 of 4 listed were there at the walk: 3 / 4 of 166, rounded.
        assert_eq!(by(&r, "missed").outside, Some(125.0));
        assert_eq!(by(&r, "missed").rust, Some(166.0));
        // The walk removes folders as it judges them and stamps its status when it ends: a removal in the minutes
        // before the stamp is one of the walk's own, and the folder was found by it.
        let text = status_text(
            2,
            "[\"/c/1\",\"/c/2\",\"/c/3\",\"/c/4\"]",
            166,
            "[]",
            0,
            0,
            0,
        );
        std::fs::write(dir.join("status.json"), text).unwrap();
        let r = check(&dir, &probes);
        assert_eq!(by(&r, "missed").outside, Some(125.0));
        // A removal hours before the walk does not count as found by it.
        add_lines(
            &dir,
            "rust.log",
            &[act_at(
                NOW - 3 * H,
                "\"act\":\"remove\",\"subject\":\"folder\",\"rule\":\"temp\",\"target\":\"/c/4\",\"freedBytes\":1",
            )],
        );
        let r = check(&dir, &probes);
        assert_eq!(by(&r, "missed").outside, Some(125.0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missed_is_zero_on_both_sides_when_the_walk_found_and_listed_none() {
        let dir = full_setup("missedzero");
        std::fs::write(
            dir.join("status.json"),
            status_text(10, "[]", 0, "[]", 0, 0, 0),
        )
        .unwrap();
        let r = check(&dir, &machine());
        assert_eq!(by(&r, "missed").rust, Some(0.0));
        assert_eq!(by(&r, "missed").outside, Some(0.0));
        assert!(by(&r, "missed").ok);
        // A count with no listed folder cannot be read from outside: it stays empty, never the app's number.
        std::fs::write(
            dir.join("status.json"),
            status_text(10, "[]", 7, "[]", 0, 0, 0),
        )
        .unwrap();
        let r = check(&dir, &machine());
        assert_eq!(by(&r, "missed").outside, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_engine_is_found_by_its_name_and_folder_when_lsof_names_no_program() {
        let out = "  501 /sbin/launchd\n 29388 /x/rust/target/release/swarmjanitor-rs --dir /h/.sj --roots-from-cache yes\n 29390 /x/swarmjanitor-rs --dir /h/other\n 29391 grep swarmjanitor-rs --dir /h/.sj\n";
        assert_eq!(engine_pid_from_ps(out, "/h/.sj"), Some(29388.0));
        assert_eq!(engine_pid_from_ps(out, "/h/none"), None);
        assert_eq!(engine_pid_from_ps("", "/h/.sj"), None);
    }

    #[test]
    fn memory_and_processor_are_read_from_one_reading_of_the_engine_by_id() {
        let dir = setup("usage");
        let probes = Fake {
            usage: Some(Usage {
                rss_mb: 80.0,
                footprint_mb: 46.84,
                peak_mb: 46.84,
                window_cpu_sec: 3.624,
                window_sec: 60.0,
                life_cpu_sec: 0.0,
                life_sec: 0.0,
            }),
            ..fake()
        };
        let r = check(&dir, &probes);
        assert_eq!(by(&r, "memory-used").outside, Some(47.0));
        assert_eq!(by(&r, "processor-used").outside, Some(6.04));
        // With no engine to read, the outside side is empty and never copies the app's own number.
        let gone = Fake {
            pid: None,
            ..fake()
        };
        let r = check(&dir, &gone);
        assert_eq!(by(&r, "memory-used").outside, None);
        assert_eq!(by(&r, "processor-used").outside, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn with_no_line_memory_used_is_the_footprint_and_processor_used_the_share_over_the_whole_run() {
        // The engine wrote no line: memory is the footprint now (7), and the share is over the whole run, not the last
        // minute of CPU (2%).
        let dir = setup("peaklife");
        let probes = Fake {
            usage: Some(Usage {
                rss_mb: 20.0,
                footprint_mb: 7.0,
                peak_mb: 46.84,
                window_cpu_sec: 1.2,
                window_sec: 60.0,
                life_cpu_sec: 4_434.0,
                life_sec: 60_000.0,
            }),
            ..fake()
        };
        let r = check(&dir, &probes);
        assert_eq!(by(&r, "memory-used").outside, Some(7.0));
        assert_eq!(by(&r, "processor-used").outside, Some(7.39));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn after_a_restart_the_app_numbers_come_from_the_lines_since_the_engine_started() {
        // The engine before the restart used little; the engine that runs now was read at 15.67 percent over its nine
        // minutes. The app's processor number is of the lines since it started; memory is the median of the window's
        // lines on both sides.
        let dir = setup("restart");
        add_lines(
            &dir,
            "rust.log",
            &[
                self_line(300, 40.0, 46.84, 1.0),
                self_line(200, 40.0, 46.84, 3.0),
                self_line(8, 10.0, 11.0, 15.0),
                self_line(4, 10.0, 11.0, 16.0),
                self_line(1, 10.0, 11.0, 16.0),
            ],
        );
        let probes = Fake {
            usage: Some(Usage {
                rss_mb: 20.0,
                footprint_mb: 10.0,
                peak_mb: 11.0,
                window_cpu_sec: 9.0,
                window_sec: 60.0,
                life_cpu_sec: 84.6,
                life_sec: 540.0,
            }),
            ..fake()
        };
        let r = check(&dir, &probes);
        assert_eq!(by(&r, "memory-used").outside, Some(10.0));
        assert_eq!(by(&r, "memory-used").rust, Some(10.0));
        assert!(by(&r, "memory-used").ok);
        assert_eq!(by(&r, "processor-used").outside, Some(15.67));
        assert!(by(&r, "processor-used").ok);
        // A far-off outside processor reading still fails.
        let far = Fake {
            usage: Some(Usage {
                peak_mb: 90.0,
                footprint_mb: 90.0,
                life_cpu_sec: 400.0,
                ..probes.usage.unwrap()
            }),
            ..fake()
        };
        let r = check(&dir, &far);
        assert!(!by(&r, "processor-used").ok);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_restart_with_a_first_walk_and_no_line_yet_reads_the_running_engine_on_both_sides() {
        // `ps` answers after the reading window (60 s): its run time of 16 minutes is of that later moment, so the
        // engine started 15 minutes before the check. The old engine's line of 16 minutes ago is not of this engine.
        let dir = setup("firstwalk");
        add_lines(
            &dir,
            "rust.log",
            &[
                self_line(30, 40.0, 46.0, 2.03),
                self_line(16, 40.0, 46.0, 2.03),
            ],
        );
        let probes = Fake {
            usage: Some(Usage {
                rss_mb: 20.0,
                footprint_mb: 10.0,
                peak_mb: 11.0,
                window_cpu_sec: 21.0,
                window_sec: 60.0,
                life_cpu_sec: 340.0,
                life_sec: 960.0,
            }),
            ..fake()
        };
        let r = check(&dir, &probes);
        assert_eq!(by(&r, "processor-used").outside, Some(35.42));
        assert_eq!(by(&r, "processor-used").rust, Some(35.42));
        assert!(by(&r, "processor-used").ok);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn after_a_restart_each_self_line_counts_for_the_time_it_covers() {
        // The engine ran 9 minutes and wrote no line while its first walk ran: the first line holds 90 percent of the
        // 7 minutes before it, the second 2 percent of the minute after. The share over the run is 79, not the mean 46.
        let dir = setup("timed");
        add_lines(
            &dir,
            "rust.log",
            &[
                self_line(2, 10.0, 11.0, 90.0),
                self_line(1, 10.0, 11.0, 2.0),
            ],
        );
        let probes = Fake {
            usage: Some(Usage {
                rss_mb: 20.0,
                footprint_mb: 10.0,
                peak_mb: 11.0,
                window_cpu_sec: 9.0,
                window_sec: 60.0,
                life_cpu_sec: 474.0,
                life_sec: 600.0,
            }),
            ..fake()
        };
        let r = check(&dir, &probes);
        assert_eq!(by(&r, "processor-used").rust, Some(79.0));
        assert_eq!(by(&r, "processor-used").outside, Some(79.0));
        assert!(by(&r, "processor-used").ok);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn left_alone_is_read_from_the_sizes_the_outside_reading_has_just_taken() {
        // The walk sizes 1 of the 2 folders it lists, so the app's own number is an estimate (4.1 GB); the first run
        // after the list changed has no outside size yet. Both sides read the 2 folders once they are sized (3.07 GB).
        let dir = full_setup("leftfirst");
        let text = status_text(10, "[]", 0, "[\"/k/1\",\"/k/2\"]", 2, 1, 2_048_000_000);
        std::fs::write(dir.join("status.json"), text).unwrap();
        let _ = std::fs::remove_file(dir.join(DU_FILE));
        let r = check(&dir, &machine());
        assert_eq!(by(&r, "left-alone").outside, Some(3.07));
        assert_eq!(by(&r, "left-alone").rust, Some(3.07));
        assert!(by(&r, "left-alone").ok);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_folder_a_tool_makes_again_is_right_on_both_sides_and_one_the_engine_removes_again_is_wrong(
    ) {
        // /t/again is on disk (its owner made it again after the removal). The app calls a removal wrong only when the
        // engine removes the same folder again within a day, and the outside reading now says the same.
        let dir = scratch("settle");
        let old = format!(
            "{{\"at\":\"{}\",\"engine\":\"rust\",\"event\":\"events\"}}",
            iso(NOW - 40 * 24 * H)
        );
        let rm = "\"act\":\"remove\",\"subject\":\"folder\",\"rule\":\"temp\",\"target\":\"/t/again\",\"freedBytes\":500";
        for minutes in [5, 15, 300] {
            write_lines(
                &dir,
                "rust.log",
                &[old.clone(), act_at(NOW - minutes * 60_000, rm)],
            );
            let r = check(&dir, &fake());
            assert_eq!(by(&r, "right").outside, Some(1.0));
            assert_eq!(by(&r, "right").rust, Some(1.0));
            assert_eq!(by(&r, "wrong").outside, Some(0.0));
            assert_eq!(by(&r, "wrong").rust, Some(0.0));
            assert!(by(&r, "right").ok && by(&r, "wrong").ok);
        }
        write_lines(
            &dir,
            "rust.log",
            &[
                old,
                act_at(NOW - 300 * 60_000, rm),
                act_at(NOW - 200 * 60_000, rm),
            ],
        );
        let r = check(&dir, &fake());
        assert_eq!(by(&r, "right").outside, Some(1.0));
        assert_eq!(by(&r, "wrong").outside, Some(1.0));
        assert_eq!(by(&r, "right").rust, Some(1.0));
        assert_eq!(by(&r, "wrong").rust, Some(1.0));
        assert!(by(&r, "right").ok && by(&r, "wrong").ok);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn memory_used_is_the_median_of_the_same_lines_on_both_sides_whatever_the_peak_or_the_footprint(
    ) {
        // Lines of the engine before and after a restart: the highest peak (204.97) and the footprint now (51) are
        // neither side's reading; both read the median of the window's `rssMb`.
        let dir = setup("median");
        add_lines(
            &dir,
            "rust.log",
            &[
                self_line(300, 110.0, 204.97, 5.0),
                self_line(200, 113.88, 204.97, 5.0),
                self_line(100, 120.0, 204.97, 5.0),
            ],
        );
        let r = check(&dir, &fake());
        assert_eq!(by(&r, "memory-used").rust, Some(113.88));
        assert_eq!(by(&r, "memory-used").outside, Some(113.88));
        assert!(by(&r, "memory-used").ok);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_peak_line_of_the_footprint_tool_is_read_apart_from_the_footprint_line() {
        let out = "x\nphys_footprint: 7.0 MB\nphys_footprint_peak: 46.8 MB\n";
        assert_eq!(parse_footprint(out), Some(7.0));
        assert_eq!(parse_footprint_peak(out), Some(46.8));
        assert_eq!(parse_footprint_peak("phys_footprint: 7 MB"), None);
    }

    #[test]
    fn a_left_alone_with_no_value_on_either_side_is_never_ok() {
        assert!(!same(None, None, "left-alone"));
        assert_eq!(outside_reason(None, None, None, false), "both empty");
        assert_eq!(
            outside_reason(Some(3.07), None, None, false),
            "outside empty"
        );
    }

    #[test]
    fn the_machine_readers_parse_what_the_tools_print() {
        let p = parse_programs("    1 /sbin/launchd\n  412 /Applications/Some App.app/Contents/MacOS/Some App\n junk\n");
        assert_eq!(p.get(&1f64.to_bits()).map(String::as_str), Some("launchd"));
        assert_eq!(
            p.get(&412f64.to_bits()).map(String::as_str),
            Some("Some App")
        );
        assert_eq!(p.len(), 2);
        assert_eq!(parse_footprint("x\nphys_footprint: 3.5 MB\n"), Some(3.5));
        assert_eq!(parse_footprint("phys_footprint: 512 KB"), Some(0.5));
        assert_eq!(parse_footprint("phys_footprint: 2 GB"), Some(2048.0));
        assert_eq!(parse_footprint("nothing"), None);
        let d = parse_du("12\t/a b\nbad\n7\t/c\n");
        assert_eq!(
            (d.get("/a b"), d.get("/c"), d.len()),
            (Some(&12.0), Some(&7.0), 2)
        );
    }

    #[test]
    fn javascript_values_read_and_print_as_node_does() {
        assert_eq!(iso(NOW), "2026-12-24T12:00:00.000Z");
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        let p = |s: &str| date_parse(Some(&Json::Str(s.into())));
        assert_eq!(p("2026-12-24T12:00:00.000Z"), NOW as f64);
        assert_eq!(p("2026-12-24T10:00:00.1234Z"), 1_798_106_400_123.0);
        assert_eq!(p("2026-12-24"), 1_798_070_400_000.0);
        assert_eq!(p("2026-02-30"), 1_772_409_600_000.0);
        assert_eq!(p("2026-12-24T13:00:00+01:00"), NOW as f64);
        assert!(p("yesterday").is_nan());
        assert!(date_parse(None).is_nan());
        assert_eq!(num_str(3.07), "3.07");
        assert_eq!(num_str(1e21), "1e+21");
        assert_eq!(num_str(1.5e-7), "1.5e-7");
        assert_eq!(num_str(-0.0), "0");
        assert_eq!(js_number(" 12\n"), 12.0);
        assert_eq!(js_number(""), 0.0);
        assert_eq!(js_number("0x18"), 24.0);
        assert!(js_number("12abc").is_nan());
        assert!(js_number("inf").is_nan());
        assert_eq!(js_round(2.5), 3.0);
        assert_eq!(js_round(-2.5), -2.0);
        assert_eq!(label("/usr/bin/zz-made-up --flag"), "zz-made-up");
        assert_eq!(label("node /x/y/server.mjs --port 1"), "node server.mjs");
        assert_eq!(label("python3 -m thing"), "python3");
        assert_eq!(
            name_of(Some(&Json::Str("12  (alpha beta)".into()))),
            "alpha beta"
        );
        assert_eq!(id_and_name("12  (a)", false), None);
    }
}
