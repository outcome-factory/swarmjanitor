//! Two hourly checks of the Node engine, in Rust: the score check (`src/score-check.mjs`, `ops/score-check.mjs`) and the
//! space-view check (`src/space-check.mjs`). Each reads saved data in the settings folder and appends its lines to
//! `results.jsonl` with the same keys, values and key order as the Node writer.
//!
//! The score check works out the 11 scorecard numbers twice for one window: once the way the app's scorecard does
//! (`scorecard` in `src/api.mjs` through `afterNumbers` of `src/after.mjs`) and once the way the separate script does
//! (`numbersFromLog`), and writes one line for each number:
//! `{"at","check":"score","case":"<number>","ok":<bool>,"reason":"<why>"}`.
//!
//! The space-view check sizes each listed folder of the walk's `status.json` again with `du` and writes one line for each
//! view: `{"at","check":"space-view","case":"agent"|"session"|"kind","ok":<bool>,"unknownPct":<n>}`.

use crate::before::{date_parse, num, read_log};
use crate::fullpass::append_line;
use crate::json::{self, Json};
use crate::log::{iso, json_string};
use crate::names::label_here;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

const MIN: f64 = 60_000.0;
const HOUR: f64 = 60.0 * MIN;
const DAY: f64 = 24.0 * HOUR;
/// An ended process seen again this soon after its end freed nothing (`BACK_MS` of `src/after.mjs`).
const BACK_MS: f64 = 10.0 * MIN;
const STATES: [&str; 4] = ["clearable", "backstop", "never", "kept"];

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

/// The scorecard's own name for each case, in the order of `CASES`.
pub const FIELDS: [&str; 11] = [
    "right",
    "wrong",
    "missed",
    "unclassifiedGb",
    "diskFreedBytes",
    "ownMemoryMb",
    "ownCpuPct",
    "memoryFreedMb",
    "processesStopped",
    "cpuFreed",
    "hotTimes",
];

/// The 11 numbers in the order of `CASES`; `None` is a number that is empty (null).
pub type Numbers = [Option<f64>; 11];

/// A shape of saved data the Node code throws on (it then writes nothing): a `rows` that is not a list, or a null row.
#[derive(Debug, PartialEq)]
pub struct Refused;

// ---- small JavaScript rules ----

/// JavaScript `Math.round`.
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// `Math.round(x * 10 ** k) / 10 ** k`.
fn round_to(x: f64, k: i32) -> f64 {
    let p = 10f64.powi(k);
    js_round(x * p) / p
}

/// JavaScript truthiness of a member (`undefined` is `None`).
fn truthy(v: Option<&Json>) -> bool {
    match v {
        None | Some(Json::Null) => false,
        Some(Json::Bool(b)) => *b,
        Some(Json::Num(n)) => *n != 0.0 && !n.is_nan(),
        Some(Json::Str(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// The value when it is a finite number (`Number.isFinite`).
fn fin(v: Option<&Json>) -> Option<f64> {
    v.and_then(Json::as_f64).filter(|n| n.is_finite())
}

/// A member, with `null` read as missing (`a ?? b` takes `b` for both).
fn given(v: Option<&Json>) -> Option<&Json> {
    v.filter(|j| !matches!(j, Json::Null))
}

/// A number as JavaScript prints it in a template string.
pub fn js_num(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let a = n.abs();
    if a == 0.0 || (1e-6..1e21).contains(&a) {
        return num(n);
    }
    let e = format!("{n:e}");
    match e.split_once('e') {
        Some((m, x)) if !x.starts_with('-') => format!("{m}e+{x}"),
        _ => e,
    }
}

/// `String(x)` of a member.
fn js_str(v: Option<&Json>) -> String {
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
                x => js_str(Some(x)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Json::Obj(_)) => "[object Object]".into(),
    }
}

/// `Date.parse` of a member: NaN for anything that is not a date text.
fn parse_time(v: Option<&Json>) -> f64 {
    v.and_then(Json::as_str).map_or(f64::NAN, date_parse)
}

fn time_of(l: &Json) -> f64 {
    parse_time(l.get("at"))
}

/// JavaScript `\s`.
fn js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// `target.replace(/^\d+\s*/, "")`: the target without its leading process number.
fn without_pid(t: &str) -> &str {
    let rest = t.trim_start_matches(|c: char| c.is_ascii_digit());
    if rest.len() == t.len() {
        return t;
    }
    rest.trim_start_matches(js_space)
}

/// `target.replace(/^\d+\s*\((.*)\)$/, "$1")`: the short name inside the brackets of `"<pid> (<name>)"`.
fn bracket_name(t: &str) -> &str {
    let rest = t.trim_start_matches(|c: char| c.is_ascii_digit());
    if rest.len() == t.len() {
        return t;
    }
    let rest = rest.trim_start_matches(js_space);
    match rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        Some(inner) if !inner.contains(['\n', '\r', '\u{2028}', '\u{2029}']) => inner,
        _ => t,
    }
}

/// A JavaScript `Map` key for a member: values of one type and text are one key; an object is a key of its own.
fn map_key(v: Option<&Json>, own: usize) -> String {
    match v {
        None => "u".into(),
        Some(Json::Null) => "z".into(),
        Some(Json::Bool(b)) => format!("b{b}"),
        Some(Json::Num(n)) => format!("n{}", js_num(*n)),
        Some(Json::Str(s)) => format!("s{s}"),
        Some(_) => format!("o{own}"),
    }
}

/// The JSON text of a number as `JSON.stringify` writes it.
fn json_num(n: f64) -> String {
    if n.is_finite() {
        js_num(n)
    } else {
        "null".into()
    }
}

// ---- reading the saved data ----

/// `readJson`: the parsed file, or `None` when it is missing or not JSON.
fn read_json(path: &Path) -> Option<Json> {
    json::parse(&std::fs::read_to_string(path).ok()?)
}

/// The Rust log lines the engine log takes: acts, hot spells and the engine's own lines.
fn rust_lines(dir: &Path) -> Vec<Json> {
    read_log(&dir.join("rust.log"))
        .into_iter()
        .filter(|l| {
            truthy(l.get("act"))
                || truthy(l.get("memorySpell"))
                || truthy(l.get("cpuSpell"))
                || truthy(l.get("self"))
        })
        .collect()
}

/// The Node log then the Rust lines, oldest first by time (a time that cannot be read is 0), file order on a tie.
fn by_time(lines: Vec<Json>) -> Vec<Json> {
    let mut keyed: Vec<(f64, usize, Json)> = lines
        .into_iter()
        .enumerate()
        .map(|(i, l)| {
            let t = time_of(&l);
            (if t.is_nan() { 0.0 } else { t }, i, l)
        })
        .collect();
    keyed.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    keyed.into_iter().map(|(_, _, l)| l).collect()
}

/// The log as the script reads it: always sorted by time.
pub fn script_log(dir: &Path) -> Vec<Json> {
    let mut all = read_log(&dir.join("engine.log"));
    all.extend(rust_lines(dir));
    by_time(all)
}

/// The log as the app reads it (`readEngineLog`): the Node log as it is when the Rust log adds nothing, else sorted.
pub fn app_log(dir: &Path) -> Vec<Json> {
    let node = read_log(&dir.join("engine.log"));
    let rust = rust_lines(dir);
    if rust.is_empty() {
        return node;
    }
    let mut all = node;
    all.extend(rust);
    by_time(all)
}

/// The readings of `results.jsonl` and its old copy with a readable time of at least 0.
fn read_results(dir: &Path) -> Vec<Json> {
    read_log(&dir.join("results.jsonl"))
        .into_iter()
        .filter(|r| time_of(r) >= 0.0)
        .collect()
}

/// True when the last line of `check` is under an hour before `now`.
fn ran_within_hour(dir: &Path, check: &str, now: i64) -> bool {
    let last = read_results(dir)
        .iter()
        .filter(|r| r.get("check").and_then(Json::as_str) == Some(check))
        .map(time_of)
        .filter(|t| t.is_finite())
        .fold(None, |m: Option<f64>, t| Some(m.map_or(t, |m| m.max(t))));
    last.is_some_and(|m| (now as f64) - m < HOUR)
}

// ---- the shared parts of both readings ----

fn act_of(l: &Json) -> Option<&Json> {
    l.get("act").filter(|a| truthy(Some(a)))
}

/// `l.act?.done`: a done act.
fn done(l: &Json) -> bool {
    act_of(l).is_some_and(|a| truthy(a.get("done")))
}

fn act_is(l: &Json, what: &str) -> bool {
    act_of(l).and_then(|a| a.get("act")).and_then(Json::as_str) == Some(what)
}

fn act_num(l: &Json, field: &str) -> Option<f64> {
    fin(act_of(l).and_then(|a| a.get(field)))
}

/// The respawn lines: the short name of the respawned command and the time.
fn respawns(lines: &[Json]) -> Vec<(String, f64)> {
    lines
        .iter()
        .filter(|l| l.get("relief").and_then(Json::as_str) == Some("respawning"))
        .filter_map(|l| Some((label_here(l.get("name")?.as_str()?), time_of(l))))
        .collect()
}

/// An ended program whose short name respawned within ten minutes after its end.
fn respawned(l: &Json, backs: &[(String, f64)]) -> bool {
    let target = js_str(act_of(l).and_then(|a| a.get("target")));
    let name = bracket_name(&target);
    let t = time_of(l);
    backs
        .iter()
        .any(|(n, bt)| n == name && *bt >= t && *bt - t <= BACK_MS)
}

/// The thing an act cleared: the same folder, or the same rule and program.
fn thing_key(l: &Json, process: &str, folder: &str) -> String {
    let a = act_of(l);
    let target = js_str(a.and_then(|a| a.get("target")));
    if a.and_then(|a| a.get("subject")).and_then(Json::as_str) == Some("process") {
        let rule = js_str(a.and_then(|a| a.get("rule")));
        format!("{process}{rule}:{}", without_pid(&target))
    } else {
        format!("{folder}{target}")
    }
}

fn sum(xs: impl Iterator<Item = Option<f64>>) -> f64 {
    xs.flatten().sum()
}

/// The engine's own lines among `inside`: the Rust engine's when it wrote any, else all.
fn self_values<'a>(inside: &[&'a Json]) -> Vec<&'a Json> {
    let lines: Vec<&Json> = inside
        .iter()
        .copied()
        .filter(|l| truthy(l.get("self")))
        .collect();
    let rust = |l: &&Json| l.get("engine").and_then(Json::as_str) == Some("rust");
    let pick: Vec<&Json> = if lines.iter().any(rust) {
        lines.into_iter().filter(rust).collect()
    } else {
        lines
    };
    pick.into_iter().filter_map(|l| l.get("self")).collect()
}

fn peak_of(s: &Json) -> Option<f64> {
    fin(given(s.get("peakMb")).or_else(|| s.get("rssMb")))
}

fn rows_of(status: Option<&Json>) -> Option<&Json> {
    given(status.and_then(|s| s.get("rows")))
}

fn member<'a>(row: &'a Json, group: &str, st: &str) -> Option<&'a Json> {
    row.get(group).and_then(|g| g.get(st))
}

// ---- the script's numbers (`numbersFromLog`) ----

/// The 11 numbers for [from, to) the way the separate script reads them from the log lines (oldest first) and the
/// status file. A number the log cannot give is `None`.
pub fn script_numbers(
    lines: &[Json],
    status: Option<&Json>,
    from: f64,
    to: f64,
) -> Result<Numbers, Refused> {
    let times: Vec<f64> = lines
        .iter()
        .map(time_of)
        .filter(|t| t.is_finite())
        .collect();
    let lo = times.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = times.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if times.is_empty() || lo >= to || hi < from {
        return Ok([None; 11]);
    }
    let at = |i: usize| time_of(&lines[i]);
    let inside: Vec<usize> = (0..lines.len())
        .filter(|&i| at(i) >= from && at(i) < to)
        .collect();
    // The cleared lines of each folder or program, oldest first.
    let mut all: Vec<usize> = (0..lines.len())
        .filter(|&i| done(&lines[i]) && (act_is(&lines[i], "remove") || act_is(&lines[i], "end")))
        .collect();
    let sort_key = |i: usize| {
        let t = at(i);
        if t.is_nan() {
            0.0
        } else {
            t
        }
    };
    all.sort_by(|&a, &b| sort_key(a).total_cmp(&sort_key(b)));
    let mut by_key: HashMap<String, Vec<usize>> = HashMap::new();
    let mut place: HashMap<usize, (String, usize)> = HashMap::new();
    for &i in &all {
        let k = thing_key(&lines[i], "p:", "f:");
        let list = by_key.entry(k.clone()).or_default();
        place.insert(i, (k, list.len()));
        list.push(i);
    }
    let comes_back = |i: usize| {
        let Some((k, p)) = place.get(&i) else {
            return false;
        };
        by_key[k][p + 1..].iter().any(|&j| at(j) - at(i) <= DAY)
    };
    let backs = respawns(lines);
    let mine: Vec<usize> = inside
        .iter()
        .copied()
        .filter(|&i| done(&lines[i]))
        .collect();
    let removes: Vec<usize> = mine
        .iter()
        .copied()
        .filter(|&i| act_is(&lines[i], "remove"))
        .collect();
    // One program ended more than once is one program, judged by its last end in the window.
    let mut end_keys: Vec<String> = Vec::new();
    let mut ends: HashMap<String, usize> = HashMap::new();
    for &i in mine.iter().filter(|&&i| act_is(&lines[i], "end")) {
        let k = map_key(act_of(&lines[i]).and_then(|a| a.get("target")), i);
        if ends.insert(k.clone(), i).is_none() {
            end_keys.push(k);
        }
    }
    let stayed =
        |i: usize| !comes_back(i) && !(act_is(&lines[i], "end") && respawned(&lines[i], &backs));
    let right: Vec<usize> = removes
        .iter()
        .copied()
        .chain(end_keys.iter().map(|k| ends[k]))
        .filter(|&i| stayed(i))
        .collect();
    // A spell both engines saw is one spell: of two of one kind with the start and the end within 2 seconds, count one.
    let mut spells = 0;
    for k in ["memorySpell", "cpuSpell"] {
        let mut found: Vec<(f64, f64)> = lines
            .iter()
            .filter_map(|l| l.get(k))
            .filter(|s| truthy(Some(s)))
            .map(|s| (parse_time(s.get("start")), parse_time(s.get("end"))))
            .filter(|(s, e)| *s < to && *e >= from)
            .collect();
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut kept: Vec<(f64, f64)> = Vec::new();
        for s in found {
            if !kept
                .iter()
                .any(|o| (o.0 - s.0).abs() <= 2000.0 && (o.1 - s.1).abs() <= 2000.0)
            {
                kept.push(s);
            }
        }
        spells += kept.len();
    }
    let inside_lines: Vec<&Json> = inside.iter().map(|&i| &lines[i]).collect();
    let selfs = self_values(&inside_lines);
    let peaks: Vec<f64> = selfs.iter().filter_map(|s| peak_of(s)).collect();
    let cpus: Vec<f64> = selfs.iter().filter_map(|s| fin(s.get("cpuPct"))).collect();
    let rows: &[Json] = match rows_of(status) {
        None => &[],
        Some(Json::Arr(a)) => a,
        Some(_) => return Err(Refused),
    };
    if rows.iter().any(|r| matches!(r, Json::Null)) {
        return Err(Refused);
    }
    let walked = {
        let w = parse_time(status.and_then(|s| s.get("at")));
        w >= from && w <= to
    };
    let left = |g: &str| {
        sum(rows
            .iter()
            .flat_map(|r| ["kept", "never", "backstop"].map(|s| fin(member(r, g, s)))))
    };
    let (bytes, sized, counts) = (left("bytes"), left("sized"), left("counts"));
    // Measured when every folder is sized, else the mean of the sized times the folders found (src/left-alone.mjs).
    let left_alone_gb = if sized >= counts {
        bytes
    } else {
        bytes / sized * counts
    };
    let right_sum = |what: &str, field: &str| {
        sum(right
            .iter()
            .filter(|&&i| act_is(&lines[i], what))
            .map(|&i| act_num(&lines[i], field)))
    };
    Ok([
        Some(right.len() as f64),
        Some((removes.len() + ends.len()) as f64 - right.len() as f64),
        walked.then(|| sum(rows.iter().map(|r| fin(member(r, "counts", "clearable"))))),
        (walked && sized > 0.0 && counts > 0.0).then(|| round_to(left_alone_gb / 1e9, 2)),
        Some(right_sum("remove", "freedBytes")),
        (!peaks.is_empty()).then(|| peaks.iter().copied().fold(f64::NEG_INFINITY, f64::max)),
        (!cpus.is_empty()).then(|| round_to(cpus.iter().sum::<f64>() / cpus.len() as f64, 2)),
        Some(right_sum("end", "freedMb")),
        Some(ends.len() as f64),
        Some(round_to(right_sum("end", "freedCpuPct"), 1)),
        Some(spells as f64),
    ])
}

// ---- the app's numbers (`scorecard` of src/api.mjs, `afterNumbers` of src/after.mjs) ----

/// The spells of one kind that touch [from, to) as `(start, end)` in ms, oldest first, a spell both engines saw
/// counted once (`spellPoints`).
fn spell_points(lines: &[Json], kind: &str, from: f64, to: f64) -> Vec<(f64, f64)> {
    let field = format!("{kind}Spell");
    let mut found: Vec<(f64, f64)> = lines
        .iter()
        .filter_map(|l| l.get(&field))
        .filter(|s| truthy(Some(s)))
        .map(|s| (parse_time(s.get("start")), parse_time(s.get("end"))))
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

/// Whether the log reaches into [from, to): a line inside it, or a spell that spans an hour of it.
fn covers(lines: &[Json], spans: &[(f64, f64)], from: f64, to: f64) -> bool {
    if lines.iter().map(time_of).any(|t| t >= from && t < to) {
        return true;
    }
    spans.iter().any(|&(s, e)| {
        let last = ((e.min(to - 1.0) - from) / HOUR).floor();
        let first = ((s.max(from) - from) / HOUR).floor();
        first <= last
    })
}

/// The act lines (done, the whole log) whose thing was cleared again within a day.
fn came_back(lines: &[Json]) -> HashSet<usize> {
    let mut acts: Vec<(usize, f64, String)> = (0..lines.len())
        .filter(|&i| {
            done(&lines[i])
                && (act_is(&lines[i], "remove") || act_is(&lines[i], "end"))
                && time_of(&lines[i]).is_finite()
        })
        .map(|i| {
            (
                i,
                time_of(&lines[i]),
                thing_key(&lines[i], "process:", "folder:"),
            )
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

/// `walkNumbers`: `missed` and `unclassifiedGb` of the last walk.
fn walk_numbers(status: Option<&Json>) -> Result<(f64, Option<f64>), Refused> {
    let rows: Vec<&Json> = match rows_of(status) {
        None => Vec::new(),
        Some(Json::Arr(a)) => a.iter().collect(),
        // A text is a list of letters to `for of`: none of them has a member.
        Some(Json::Str(_)) => Vec::new(),
        Some(_) => return Err(Refused),
    };
    let (mut missed, mut bytes, mut sized, mut found) = (0.0, 0.0, 0.0, 0.0);
    for row in rows {
        if matches!(row, Json::Null) {
            return Err(Refused);
        }
        missed += member(row, "counts", "clearable")
            .and_then(Json::as_f64)
            .unwrap_or(0.0);
        for st in ["backstop", "never", "kept"] {
            bytes += fin(member(row, "bytes", st)).unwrap_or(0.0);
            sized += fin(member(row, "sized", st)).unwrap_or(0.0);
            found += fin(member(row, "counts", st)).unwrap_or(0.0);
        }
    }
    // Measured when every folder is sized, else the mean of the sized times the folders found (src/left-alone.mjs).
    let gb = (sized > 0.0 && found > 0.0).then(|| {
        let total = if sized >= found {
            bytes
        } else {
            bytes / sized * found
        };
        round_to(total / 1e9, 2)
    });
    Ok((missed, gb))
}

/// The 11 numbers of the app's scorecard for [from, to), in the order of `CASES`.
pub fn app_numbers(
    lines: &[Json],
    status: Option<&Json>,
    from: f64,
    to: f64,
) -> Result<Numbers, Refused> {
    let memory = spell_points(lines, "memory", from, to);
    let cpu = spell_points(lines, "cpu", from, to);
    let spans: Vec<(f64, f64)> = memory.iter().chain(cpu.iter()).copied().collect();
    let mut out: Numbers = [None; 11];
    if !covers(lines, &spans, from, to) {
        return Ok(out);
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
    let back = came_back(lines);
    let backs = respawns(lines);
    let won: HashSet<usize> = acts
        .iter()
        .copied()
        .filter(|&i| {
            !back.contains(&i) && !(act_is(&lines[i], "end") && respawned(&lines[i], &backs))
        })
        .collect();
    let removes = acts
        .iter()
        .filter(|&&i| act_is(&lines[i], "remove"))
        .count();
    // A process the log says it ended more than once is one process, judged by its last end in the window.
    let mut end_keys: Vec<String> = Vec::new();
    let mut last: HashMap<String, usize> = HashMap::new();
    for &i in acts.iter().filter(|&&i| act_is(&lines[i], "end")) {
        let target = given(act_of(&lines[i]).and_then(|a| a.get("target")));
        let k = map_key(target, i);
        let k = if target.is_none() { format!("o{i}") } else { k };
        if last.insert(k.clone(), i).is_none() {
            end_keys.push(k);
        }
    }
    let ended: Vec<usize> = end_keys.iter().map(|k| last[k]).collect();
    let ended_won: Vec<usize> = ended.iter().copied().filter(|i| won.contains(i)).collect();
    let won_removes: Vec<usize> = acts
        .iter()
        .copied()
        .filter(|i| won.contains(i) && act_is(&lines[*i], "remove"))
        .collect();
    let right = ended_won.len() + won_removes.len();
    let inside_lines: Vec<&Json> = inside.iter().map(|&i| &lines[i]).collect();
    let selfs = self_values(&inside_lines);
    let mem: Vec<f64> = selfs.iter().filter_map(|s| peak_of(s)).collect();
    let cpus: Vec<f64> = selfs.iter().filter_map(|s| fin(s.get("cpuPct"))).collect();
    let (own_mb, own_cpu) = if mem.is_empty() {
        (None, None)
    } else {
        (
            Some(mem.iter().copied().fold(f64::NEG_INFINITY, f64::max)),
            (!cpus.is_empty()).then(|| round_to(cpus.iter().sum::<f64>() / cpus.len() as f64, 2)),
        )
    };
    let sum_of = |list: &[usize], field: &str| sum(list.iter().map(|&i| act_num(&lines[i], field)));
    out = [
        Some(right as f64),
        Some((ended.len() + removes) as f64 - right as f64),
        None,
        None,
        Some(sum_of(&won_removes, "freedBytes")),
        own_mb,
        own_cpu,
        Some(sum_of(&ended_won, "freedMb")),
        Some(ended.len() as f64),
        Some(round_to(sum_of(&ended_won, "freedCpuPct"), 1)),
        Some((memory.len() + cpu.len()) as f64),
    ];
    let walked = parse_time(status.and_then(|s| s.get("at")));
    if walked >= from && walked <= to {
        let (missed, gb) = walk_numbers(status)?;
        out[2] = Some(missed);
        out[3] = gb;
    }
    Ok(out)
}

// ---- the score check ----

/// Why a line is true or false: `same`, `app empty`, `script empty`, `both empty`, or `differ app=<a> script=<s>`.
pub fn reason_of(a: Option<f64>, s: Option<f64>, ok: bool) -> String {
    match (a, s) {
        _ if ok => "same".into(),
        (None, None) => "both empty".into(),
        (None, _) => "app empty".into(),
        (_, None) => "script empty".into(),
        (Some(a), Some(s)) => format!("differ app={} script={}", js_num(a), js_num(s)),
    }
}

/// One score line's verdict: both numbers given and equal within a millionth.
pub fn agrees(a: Option<f64>, s: Option<f64>) -> bool {
    match (a, s) {
        (Some(a), Some(s)) => (a - s).abs() < 1e-6 * s.abs().max(1.0),
        _ => false,
    }
}

/// What one score check found: the app's and the script's numbers and the lines it wrote.
#[derive(Debug)]
pub struct ScoreRun {
    pub app: Numbers,
    pub script: Numbers,
    pub lines: Vec<String>,
}

/// The score line of one case.
pub fn score_line(at_ms: i64, case: &str, ok: bool, reason: &str) -> String {
    let mut out = format!("{{\"at\":\"{}\",\"check\":\"score\",\"case\":", iso(at_ms));
    json_string(case, &mut out);
    out.push_str(&format!(",\"ok\":{ok},\"reason\":"));
    json_string(reason, &mut out);
    out.push_str("}\n");
    out
}

/// `scoreCheck`: compares the script's numbers with the app's for the last `hours` (6, 24, 168 or 720; any other
/// is refused, `None`) and appends the 11 lines. `None` also for saved data the Node code throws on.
pub fn score_check(dir: &Path, hours: f64, now: i64) -> Option<ScoreRun> {
    if ![6.0, 24.0, 168.0, 720.0].contains(&hours) {
        return None;
    }
    // The app reads its minute floor of now; so does the script.
    let to = ((now as f64) / MIN).floor() * MIN;
    let from = to - hours * HOUR;
    let status = read_json(&dir.join("status.json"));
    let app = app_numbers(&app_log(dir), status.as_ref(), from, to).ok()?;
    let script = script_numbers(&script_log(dir), status.as_ref(), from, to).ok()?;
    let lines: Vec<String> = CASES
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let ok = agrees(app[i], script[i]);
            score_line(now, c, ok, &reason_of(app[i], script[i], ok))
        })
        .collect();
    for l in &lines {
        append_line(dir, l);
    }
    Some(ScoreRun { app, script, lines })
}

/// `scoreHour`: one fresh set of the 11 lines for the last 24 hours, unless the last set is under an hour old.
pub fn score_hour(dir: &Path, now: i64) -> Option<ScoreRun> {
    if ran_within_hour(dir, "score", now) {
        return None;
    }
    score_check(dir, 24.0, now)
}

// ---- the space-view check ----

const SPACE_CASES: [&str; 3] = ["agent", "session", "kind"];
const AGREE_PCT: f64 = 5.0;
const UNKNOWN_MAX_PCT: f64 = 10.0;
/// A `du` of one folder that takes longer than this reads as unreadable.
const DU_LIMIT: Duration = Duration::from_secs(300);

/// One view's reading.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub case: &'static str,
    pub ok: bool,
    pub unknown_pct: f64,
    pub view_bytes: f64,
    pub measured_bytes: f64,
    /// The time of the walk the view comes from (`status.at`), when it has one.
    pub view_at: Option<String>,
    /// The time the folders were sized again.
    pub measured_at: String,
}

/// True when `path` was touched after `at_ms` (its folder time moved since the walk read it); false when that cannot
/// be told.
pub fn touched_after(path: &str, at_ms: f64) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(m) = std::fs::symlink_metadata(path) else {
        return false;
    };
    let ms = |s: i64, ns: i64| s as f64 * 1000.0 + (ns as f64 / 1e6).floor();
    f64::max(ms(m.mtime(), m.mtime_nsec()), ms(m.ctime(), m.ctime_nsec())) > at_ms
}

/// The bytes under `path` as `du` reports them (allocated blocks); 0 for a path that is gone; `None` when it cannot
/// be read.
pub fn du_bytes(path: &str) -> Option<f64> {
    if let Err(e) = std::fs::symlink_metadata(path) {
        // ENOTDIR is 20 on macOS and Linux.
        return (e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(20))
            .then_some(0.0);
    }
    let argv = ["/usr/bin/du".to_string(), "-sk".to_string()];
    let out = crate::owners::command::run_command(&argv, path, "", DU_LIMIT).ok()?;
    parse_int(&out).map(|kb| kb * 1024.0)
}

/// `Number.parseInt(text, 10)`: the leading whole number, `None` for none.
fn parse_int(text: &str) -> Option<f64> {
    let t = text.trim_start_matches(js_space);
    let (sign, rest) = match t.as_bytes().first() {
        Some(b'-') => (-1.0, &t[1..]),
        Some(b'+') => (1.0, &t[1..]),
        _ => (1.0, t),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse::<f64>().ok().map(|n| sign * n)
}

fn sum_bytes(row: &Json) -> f64 {
    STATES
        .iter()
        .filter_map(|st| fin(member(row, "bytes", st)))
        .sum()
}

/// `x?.length ?? 0` of a row's list of a state.
fn length_of(v: Option<&Json>) -> Json {
    match v {
        Some(Json::Arr(a)) => Json::Num(a.len() as f64),
        Some(Json::Str(s)) => Json::Num(s.encode_utf16().count() as f64),
        _ => Json::Num(0.0),
    }
}

/// `x ?? 0`.
fn or_zero(v: Option<&Json>) -> Json {
    given(v).cloned().unwrap_or(Json::Num(0.0))
}

/// A row whose folders are all listed and all sized; a row of capped lists (`"bytesOf":"listed"`, the light version's)
/// counts when every listed folder is sized, and its bytes are those folders' bytes.
fn complete(row: &Json) -> bool {
    if matches!(row.get("bytesOf"), Some(Json::Str(s)) if s == "listed") {
        return STATES.iter().all(|st| {
            let sized = fin(member(row, "sized", st)).unwrap_or(0.0);
            let counts = fin(member(row, "counts", st)).unwrap_or(0.0);
            let listed = fin(Some(&length_of(given(row.get(st))))).unwrap_or(0.0);
            sized >= listed && sized <= counts
        });
    }
    STATES.iter().all(|st| {
        let counts = or_zero(member(row, "counts", st));
        counts == length_of(given(row.get(st))) && or_zero(member(row, "sized", st)) == counts
    })
}

/// The folders a row lists, of every state.
fn paths_of(row: &Json) -> impl Iterator<Item = &str> {
    STATES
        .iter()
        .flat_map(move |st| match row.get(st) {
            Some(one @ Json::Str(_)) => std::slice::from_ref(one),
            Some(v) => v.arr(),
            None => &[],
        })
        .filter_map(Json::as_str)
}

/// `spaceReadings`: the three readings for a status. Pure but for `measure`, which gives a folder's bytes (`None`
/// when it cannot be read). `Err` for a null row, which the Node code throws on.
pub fn space_readings(
    status: Option<&Json>,
    measure: &mut dyn FnMut(&str) -> Option<f64>,
    touched: &mut dyn FnMut(&str, f64) -> bool,
    now_ms: i64,
) -> Result<Vec<Reading>, Refused> {
    // The view is the walk's reading (`status.at`); the separate measure is read now. A row with a folder that changed
    // in between is not comparable (the disk moves by gigabytes within minutes), so it leaves both sums.
    let view_at = parse_time(status.and_then(|s| s.get("at")));
    let rows: Vec<&Json> = match rows_of(status) {
        Some(Json::Arr(a)) => a.iter().collect(),
        _ => Vec::new(),
    };
    if rows.iter().any(|r| matches!(r, Json::Null)) {
        return Err(Refused);
    }
    // A folder inside any listed folder, of a whole row or not, is counted in the outer one.
    let paths: HashSet<&str> = rows.iter().flat_map(|r| paths_of(r)).collect();
    let is_outer = |p: &str| {
        let mut end = p.len();
        while let Some(i) = p[..end].rfind('/') {
            if i == 0 {
                break;
            }
            if paths.contains(&p[..i]) {
                return false;
            }
            end = i;
        }
        true
    };
    let mut measured: HashMap<String, Option<f64>> = HashMap::new();
    let (mut unreadable, mut view_bytes, mut measured_bytes) = (0usize, 0.0, 0.0);
    for row in rows.iter().filter(|r| complete(r)) {
        let mut sum = 0.0;
        let mut gone = false;
        for p in paths_of(row) {
            if !is_outer(p) {
                continue;
            }
            if view_at.is_finite() && touched(p, view_at) {
                gone = true;
            }
            let b = *measured
                .entry(p.to_string())
                .or_insert_with(|| measure(p).filter(|b| b.is_finite()));
            match b {
                None => unreadable += 1,
                Some(b) if b == 0.0 && sum_bytes(row) > 0.0 => gone = true,
                Some(b) => sum += b,
            }
        }
        if gone {
            continue;
        }
        view_bytes += sum_bytes(row);
        measured_bytes += sum;
    }
    let top = f64::max(view_bytes, measured_bytes);
    let agree = top > 0.0
        && unreadable == 0
        && (view_bytes - measured_bytes).abs() <= (top * AGREE_PCT) / 100.0;
    Ok(SPACE_CASES
        .iter()
        .map(|&name| {
            let (mut all, mut unknown) = (0.0, 0.0);
            for row in &rows {
                let b = sum_bytes(row);
                all += b;
                match row.get(name) {
                    None | Some(Json::Null) => unknown += b,
                    Some(Json::Str(s)) if s == "unknown" || s.is_empty() => unknown += b,
                    _ => {}
                }
            }
            let unknown_pct = if all > 0.0 {
                js_round((unknown / all) * 1000.0) / 10.0
            } else {
                0.0
            };
            Reading {
                case: name,
                ok: agree && all > 0.0 && unknown_pct <= UNKNOWN_MAX_PCT,
                unknown_pct,
                view_bytes,
                measured_bytes,
                view_at: view_at.is_finite().then(|| iso(view_at as i64)),
                measured_at: iso(now_ms),
            }
        })
        .collect())
}

/// The space-view line of one reading.
pub fn space_line(at_ms: i64, r: &Reading) -> String {
    format!(
        "{{\"at\":\"{}\",\"check\":\"space-view\",\"case\":\"{}\",\"ok\":{},\"unknownPct\":{}}}\n",
        iso(at_ms),
        r.case,
        r.ok,
        json_num(r.unknown_pct)
    )
}

/// `spaceCheck`: reads the status in `dir`, appends one line for each view and gives the readings and the lines;
/// `None`, with nothing written, for a status the Node code throws on.
pub fn space_check(
    dir: &Path,
    now: i64,
    measure: &mut dyn FnMut(&str) -> Option<f64>,
    touched: &mut dyn FnMut(&str, f64) -> bool,
) -> Option<(Vec<Reading>, Vec<String>)> {
    let status = read_json(&dir.join("status.json"));
    let readings = space_readings(status.as_ref(), measure, touched, now).ok()?;
    // A view that is not ok leaves one line: the view, both sizes and both times (no path), to find why it failed.
    let bad: String = readings
        .iter()
        .filter(|r| !r.ok)
        .map(|r| {
            format!(
                "{{\"view\":\"{}\",\"viewBytes\":{},\"measuredBytes\":{},\"viewAt\":{},\"measuredAt\":\"{}\",\"unknownPct\":{}}}\n",
                r.case,
                json_num(r.view_bytes),
                json_num(r.measured_bytes),
                r.view_at.as_ref().map_or("null".into(), |t| format!("\"{t}\"")),
                r.measured_at,
                json_num(r.unknown_pct)
            )
        })
        .collect();
    if !bad.is_empty() {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("space-check.log"))
        {
            let _ = f.write_all(bad.as_bytes());
        }
    }
    let lines: Vec<String> = readings.iter().map(|r| space_line(now, r)).collect();
    append_line(dir, &lines.concat());
    Some((readings, lines))
}

/// `spaceHour`: one fresh set of the 3 lines, unless the last set is under an hour old.
pub fn space_hour(
    dir: &Path,
    now: i64,
    measure: &mut dyn FnMut(&str) -> Option<f64>,
    touched: &mut dyn FnMut(&str, f64) -> bool,
) -> Option<(Vec<Reading>, Vec<String>)> {
    if ran_within_hour(dir, "space-view", now) {
        return None;
    }
    space_check(dir, now, measure, touched)
}

/// The value of `--name` in `args`.
fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let i = args.iter().position(|a| a == name)?;
    args.get(i + 1).map(String::as_str)
}

/// `Number(text)` for the `--hours` flag: NaN for text that is not a number.
fn js_number(text: &str) -> f64 {
    let t = text.trim_matches(js_space);
    if t.is_empty() {
        return 0.0;
    }
    t.parse::<f64>()
        .ok()
        .filter(|_| !t.contains(['i', 'I', 'n', 'N']))
        .unwrap_or(f64::NAN)
}

/// The whole job of the two Node entry points, by the first arg:
///
/// - `scores`: the hourly run (`scoreHour`, the last 24 hours, skipped when the last set is under an hour old). With
///   `--hours <n>` it is the hand run of `ops/score-check.mjs` instead: that window, never skipped.
/// - `space`: the hourly run (`spaceHour`, skipped when the last set is under an hour old), each folder sized by `du`.
///   With `--now` it is the hand run of `swarmjanitor space-check` instead: never skipped.
///
/// Gives the lines written to `results.jsonl`, each ending in a newline; none when skipped or refused.
pub fn run(dir: &Path, now_ms: i64, args: &[String]) -> Vec<String> {
    match args.first().map(String::as_str) {
        Some("scores") => match flag(args, "--hours") {
            Some(h) => score_check(dir, js_number(h), now_ms),
            None => score_hour(dir, now_ms),
        }
        .map(|r| r.lines)
        .unwrap_or_default(),
        Some("space") => {
            let mut du = |p: &str| du_bytes(p);
            let mut touched = |p: &str, at: f64| touched_after(p, at);
            if args.iter().any(|a| a == "--now") {
                space_check(dir, now_ms, &mut du, &mut touched)
                    .map(|r| r.1)
                    .unwrap_or_default()
            } else {
                space_hour(dir, now_ms, &mut du, &mut touched)
                    .map(|r| r.1)
                    .unwrap_or_default()
            }
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_prints_as_javascript_prints_it() {
        assert_eq!(js_num(3.0), "3");
        assert_eq!(js_num(4e9), "4000000000");
        assert_eq!(js_num(12.5), "12.5");
        assert_eq!(js_num(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(js_num(1e21), "1e+21");
        assert_eq!(js_num(1e-7), "1e-7");
        assert_eq!(js_num(-0.5), "-0.5");
    }

    #[test]
    fn a_reason_names_which_side_is_empty_or_the_two_values() {
        assert_eq!(reason_of(Some(1.0), Some(1.0), true), "same");
        assert_eq!(reason_of(None, Some(2.0), false), "app empty");
        assert_eq!(reason_of(Some(2.0), None, false), "script empty");
        assert_eq!(reason_of(None, None, false), "both empty");
        assert_eq!(
            reason_of(Some(2.0), Some(3.0), false),
            "differ app=2 script=3"
        );
    }

    #[test]
    fn two_numbers_agree_within_a_millionth_and_an_empty_one_never() {
        assert!(agrees(Some(1.0), Some(1.0 + 1e-9)));
        assert!(!agrees(Some(1.0), Some(1.1)));
        assert!(!agrees(None, Some(1.0)));
        assert!(!agrees(None, None));
    }

    #[test]
    fn a_target_loses_its_process_number_and_keeps_its_bracket_name() {
        assert_eq!(without_pid("13 (server-c)"), "(server-c)");
        assert_eq!(without_pid("server"), "server");
        assert_eq!(bracket_name("22 (node back.js)"), "node back.js");
        assert_eq!(bracket_name("22 node"), "22 node");
        assert_eq!(bracket_name("(x)"), "(x)");
    }

    #[test]
    fn parse_int_reads_the_leading_number_of_du() {
        assert_eq!(parse_int("123\t/x\n"), Some(123.0));
        assert_eq!(parse_int("du: no"), None);
        assert_eq!(js_number("6"), 6.0);
        assert!(js_number("six").is_nan());
    }

    #[test]
    fn hours_that_are_no_scorecard_window_are_refused() {
        let dir = std::env::temp_dir().join(format!("chk-scores-unit-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        assert!(score_check(&dir, 5.0, 0).is_none());
        assert!(!dir.join("results.jsonl").exists());
        let _ = std::fs::remove_dir(&dir);
    }
}
