//! `swarmjanitor report --since` in the Rust build: what Swarm Janitor did on this Mac over the proof window, read from
//! its own engine log (`engine.log`, and the act, spell and `self` lines of `rust.log`), beside the old tools' numbers
//! for the 7 days before the swap. The same numbers and the same text as `src/after.mjs`. It only reads files.
//! A number the log does not hold is unknown, never zero.

use crate::before::{
    coverage_text, date_parse, gb, js_round, known, no_history, num, read_log, spells_line, stamp,
    Of, DAY_MS, HOUR_MS, SLACK_MS, UNKNOWN, WINDOW_DAYS,
};
use crate::json::Json;
use crate::log::json_string;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

/// A respawn seen this soon after an end means the end freed nothing (`RELIEF.respawnMs`).
const BACK_MS: f64 = 600_000.0;
const MB: f64 = 1_048_576.0;

/// The engine log, oldest first: the Node log, and the act, spell and `self` lines of the Rust log; with none of the
/// latter, the Node log alone.
pub fn read_engine_log(dir: &Path) -> Vec<Json> {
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
    let mut all: Vec<(Json, usize)> = node.into_iter().chain(acts).zip(0..).collect();
    all.sort_by(|a, b| {
        let key = |l: &Json| {
            let t = time_of(l);
            if t.is_nan() || t == 0.0 {
                0.0
            } else {
                t
            }
        };
        key(&a.0)
            .partial_cmp(&key(&b.0))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.cmp(&b.1))
    });
    all.into_iter().map(|(l, _)| l).collect()
}

fn truthy(v: Option<&Json>) -> bool {
    match v {
        Some(Json::Bool(b)) => *b,
        Some(Json::Num(n)) => *n != 0.0 && !n.is_nan(),
        Some(Json::Str(s)) => !s.is_empty(),
        Some(Json::Arr(_)) | Some(Json::Obj(_)) => true,
        _ => false,
    }
}

/// `Date.parse(l.at)`.
fn time_of(l: &Json) -> f64 {
    match l.get("at") {
        Some(Json::Str(s)) => date_parse(s),
        _ => f64::NAN,
    }
}

fn parse_str(v: Option<&Json>) -> f64 {
    match v {
        Some(Json::Str(s)) => date_parse(s),
        _ => f64::NAN,
    }
}

fn fin(v: Option<&Json>) -> Option<f64> {
    v.and_then(Json::as_f64).filter(|n| n.is_finite())
}

/// `String(v)` of a JSON value.
fn js_str(v: Option<&Json>) -> String {
    match v {
        None => "undefined".into(),
        Some(Json::Null) => "null".into(),
        Some(Json::Bool(b)) => b.to_string(),
        Some(Json::Num(n)) => num(*n),
        Some(Json::Str(s)) => s.clone(),
        Some(other) => other.render(),
    }
}

struct Point {
    end: String,
    seconds: f64,
    at: f64,
}

fn clip_seconds(start: f64, end: f64, from: f64, to: f64) -> f64 {
    js_round((end.min(to) - start.max(from)) / 1000.0)
}

/// The spells of `kind` that touch the window, the seconds cut to the window, oldest first; a spell both engines saw
/// (start and end within 2 seconds) counts once.
fn spell_points(lines: &[Json], kind: &'static str, from: f64, to: f64) -> Vec<Point> {
    struct Raw {
        end_text: String,
        s: f64,
        e: f64,
    }
    let key = if kind == "memory" {
        "memorySpell"
    } else {
        "cpuSpell"
    };
    let mut raw: Vec<Raw> = lines
        .iter()
        .filter_map(|l| l.get(key).filter(|v| truthy(Some(v))))
        .map(|s| Raw {
            end_text: match s.get("end") {
                Some(Json::Str(t)) => t.clone(),
                _ => String::new(),
            },
            s: parse_str(s.get("start")),
            e: parse_str(s.get("end")),
        })
        .filter(|p| p.s.is_finite() && p.e.is_finite() && p.s < to && p.e >= from)
        .collect();
    raw.sort_by(|a, b| a.s.partial_cmp(&b.s).unwrap_or(std::cmp::Ordering::Equal));
    let mut kept: Vec<Raw> = Vec::new();
    for p in raw {
        let mut twin = false;
        for k in kept.iter().rev() {
            if k.s < p.s - 2000.0 {
                break;
            }
            if (k.e - p.e).abs() <= 2000.0 {
                twin = true;
                break;
            }
        }
        if !twin {
            kept.push(p);
        }
    }
    kept.into_iter()
        .map(|p| Point {
            seconds: clip_seconds(p.s, p.e, from, to),
            at: p.s,
            end: p.end_text,
        })
        .collect()
}

/// The hours of the window that hold a line of the log or that a known spell spans.
fn covered_hours_of(times: &[f64], from: f64, to: f64, spans: &[(f64, f64)]) -> usize {
    let mut hours = BTreeSet::new();
    for t in times {
        if *t >= from && *t < to {
            hours.insert(((t - from) / HOUR_MS).floor() as i64);
        }
    }
    for (start, end) in spans {
        let last = ((end.min(to - 1.0) - from) / HOUR_MS).floor() as i64;
        let mut h = ((start.max(from) - from) / HOUR_MS).floor() as i64;
        while h <= last {
            hours.insert(h);
            h += 1;
        }
    }
    hours.len()
}

fn label_of(l: &Json) -> Option<String> {
    match l.get("name") {
        Some(Json::Str(n)) => Some(crate::names::label_here(n)),
        _ => None,
    }
}

/// The line numbers of the done acts whose thing came back within a day.
fn came_back(lines: &[Json], times: &[f64]) -> HashSet<usize> {
    let key_of = |a: &Json| {
        if a.get("subject").and_then(Json::as_str) == Some("process") {
            let target = js_str(a.get("target"));
            let trimmed = target.trim_start_matches(|c: char| c.is_ascii_digit());
            let rest = if trimmed.len() == target.len() {
                target.as_str()
            } else {
                trimmed.trim_start_matches(char::is_whitespace)
            };
            format!("process:{}:{rest}", js_str(a.get("rule")))
        } else {
            format!("folder:{}", js_str(a.get("target")))
        }
    };
    let mut acts: Vec<(usize, f64, String)> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| {
            let a = l.get("act")?;
            let kind = a.get("act").and_then(Json::as_str)?;
            (truthy(a.get("done")) && (kind == "remove" || kind == "end") && times[i].is_finite())
                .then(|| (i, times[i], key_of(a)))
        })
        .collect();
    acts.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    let mut next: HashMap<String, f64> = HashMap::new();
    let mut back = HashSet::new();
    for (i, t, key) in acts.iter().rev() {
        if let Some(later) = next.get(key) {
            if later - t <= DAY_MS {
                back.insert(*i);
            }
        }
        next.insert(key.clone(), *t);
    }
    back
}

/// The line numbers of `inside` that won something: done, not a thing that came back within a day, and not an ended
/// process that respawned within `BACK_MS`.
fn won_lines(lines: &[Json], times: &[f64], inside: &[usize]) -> Vec<usize> {
    let back = came_back(lines, times);
    let backs: Vec<(String, f64)> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.get("relief").and_then(Json::as_str) == Some("respawning"))
        .filter_map(|(i, l)| label_of(l).map(|n| (n, times[i])))
        .collect();
    let respawned = |i: usize| {
        let target = js_str(lines[i].get("act").and_then(|a| a.get("target")));
        let name = inner_name(&target);
        let t = times[i];
        backs
            .iter()
            .any(|(n, bt)| *n == name && *bt >= t && bt - t <= BACK_MS)
    };
    inside
        .iter()
        .copied()
        .filter(|&i| {
            let Some(a) = lines[i].get("act") else {
                return false;
            };
            truthy(a.get("done"))
                && !back.contains(&i)
                && !(a.get("act").and_then(Json::as_str) == Some("end") && respawned(i))
        })
        .collect()
}

/// `target.replace(/^\d+\s*\((.*)\)$/, "$1")`.
fn inner_name(target: &str) -> String {
    let digits = target.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 {
        let rest = target[digits..].trim_start_matches(char::is_whitespace);
        if let Some(inner) = rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
            if !inner.contains('\n') {
                return inner.to_string();
            }
        }
    }
    target.to_string()
}

fn median(xs: &[f64]) -> f64 {
    let mut s = xs.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    if s.len() % 2 == 1 {
        s[(s.len() - 1) / 2]
    } else {
        js_round((s[s.len() / 2 - 1] + s[s.len() / 2]) / 2.0 * 10.0) / 10.0
    }
}

fn most(xs: &[f64]) -> f64 {
    xs.iter()
        .copied()
        .fold(xs[0], |a, b| if b > a { b } else { a })
}

fn least(xs: &[f64]) -> f64 {
    xs.iter()
        .copied()
        .fold(xs[0], |a, b| if b < a { b } else { a })
}

pub struct SelfNumbers {
    pub peak_mb: f64,
    pub median_mb: Option<f64>,
    pub median_cpu: Option<f64>,
    pub mean_cpu: Option<f64>,
    pub peak_cpu: Option<f64>,
}

pub struct Canaries {
    pub runs: usize,
    pub planted: f64,
    pub lost: usize,
}

/// The numbers of one window; every one is `None` when the log does not reach into it.
pub struct After {
    pub from: f64,
    pub to: f64,
    pub first_at: Option<f64>,
    pub covered: bool,
    pub covered_days: f64,
    pub covered_hours: usize,
    pub right: Option<usize>,
    pub wrong: Option<usize>,
    pub memory: Option<Of>,
    pub cpu: Option<Of>,
    pub lowest_free: Option<f64>,
    pub freed_bytes: Option<f64>,
    pub freed_cpu: Option<f64>,
    pub freed_mb: Option<f64>,
    pub ended: Option<usize>,
    pub paused: Option<usize>,
    pub removed: Option<(usize, Vec<(String, usize)>)>,
    pub alerts: Option<(usize, usize, usize)>,
    pub own: Option<SelfNumbers>,
    pub canaries: Option<Canaries>,
    pub partial: Option<f64>,
}

fn spell_numbers(lines: &[Json], kind: &'static str, from: f64, to: f64) -> Of {
    let secs: Vec<f64> = spell_points(lines, kind, from, to)
        .iter()
        .map(|p| p.seconds)
        .collect();
    Of {
        count: secs.len(),
        longest_sec: (!secs.is_empty()).then(|| most(&secs)),
    }
}

pub fn after_numbers(lines: &[Json], from: f64, to: f64) -> After {
    let times: Vec<f64> = lines.iter().map(time_of).collect();
    let finite: Vec<f64> = times.iter().copied().filter(|t| t.is_finite()).collect();
    let first = (!finite.is_empty()).then(|| least(&finite));
    let spans: Vec<(f64, f64)> = ["memory", "cpu"]
        .into_iter()
        .flat_map(|k| spell_points(lines, k, from, to))
        .map(|p| (p.at, date_parse(&p.end)))
        .collect();
    let hours = covered_hours_of(&times, from, to, &spans);
    let mut n = After {
        from,
        to,
        first_at: first,
        covered: false,
        covered_days: 0.0,
        covered_hours: 0,
        right: None,
        wrong: None,
        memory: None,
        cpu: None,
        lowest_free: None,
        freed_bytes: None,
        freed_cpu: None,
        freed_mb: None,
        ended: None,
        paused: None,
        removed: None,
        alerts: None,
        own: None,
        canaries: None,
        partial: None,
    };
    if hours == 0 {
        return n;
    }
    n.covered = true;
    n.partial = first.filter(|f| *f > from + SLACK_MS);
    n.covered_hours = hours;
    n.covered_days = js_round(hours as f64 / 24.0 * 10.0) / 10.0;
    n.memory = Some(spell_numbers(lines, "memory", from, to));
    n.cpu = Some(spell_numbers(lines, "cpu", from, to));
    let inside: Vec<usize> = (0..lines.len())
        .filter(|&i| times[i] >= from && times[i] < to)
        .collect();
    let free: Vec<f64> = inside
        .iter()
        .filter_map(|&i| fin(lines[i].get("disk").and_then(|d| d.get("lowestBytes"))))
        .collect();
    let act = |i: usize| lines[i].get("act").expect("an act line");
    let kind = |i: usize| act(i).get("act").and_then(Json::as_str).unwrap_or("");
    let done: Vec<usize> = inside
        .iter()
        .copied()
        .filter(|&i| {
            lines[i]
                .get("act")
                .is_some_and(|a| a.is_object() && truthy(a.get("done")))
        })
        .collect();
    let won = won_lines(lines, &times, &inside);
    let mut by_kind: Vec<(String, usize)> = Vec::new();
    for &i in &done {
        if kind(i) == "remove" {
            let rule = js_str(act(i).get("rule"));
            match by_kind.iter_mut().find(|(k, _)| *k == rule) {
                Some(e) => e.1 += 1,
                None => by_kind.push((rule, 1)),
            }
        }
    }
    let removes = done.iter().filter(|&&i| kind(i) == "remove").count();
    // A process the log says it ended more than once (same target) is one process, judged by its last end.
    let mut ended_once: Vec<usize> = Vec::new();
    let mut slot: HashMap<String, usize> = HashMap::new();
    for &i in done.iter().filter(|&&i| kind(i) == "end") {
        let key = match act(i).get("target") {
            None | Some(Json::Null) => format!("line:{i}"),
            Some(t) => format!("t:{}", t.render()),
        };
        match slot.get(&key) {
            Some(&at) => ended_once[at] = i,
            None => {
                slot.insert(key, ended_once.len());
                ended_once.push(i);
            }
        }
    }
    let won_set: HashSet<usize> = won.iter().copied().collect();
    let ended_won: Vec<usize> = ended_once
        .iter()
        .copied()
        .filter(|i| won_set.contains(i))
        .collect();
    let won_removes: Vec<usize> = won
        .iter()
        .copied()
        .filter(|&i| kind(i) == "remove")
        .collect();
    let won_once = ended_won.len() + won_removes.len();
    let cleared_all = ended_once.len() + removes;
    let stays = inside
        .iter()
        .filter(|&&i| truthy(lines[i].get("alert")))
        .count();
    let canary_runs: Vec<&Json> = inside
        .iter()
        .filter_map(|&i| lines[i].get("canary"))
        .filter(|c| fin(c.get("planted")).is_some())
        .collect();
    let lost: Vec<usize> = canary_runs
        .iter()
        .filter_map(|c| match c.get("lost") {
            Some(Json::Arr(l)) if !l.is_empty() => Some(l.len()),
            _ => None,
        })
        .collect();
    let self_lines: Vec<usize> = inside
        .iter()
        .copied()
        .filter(|&i| truthy(lines[i].get("self")))
        .collect();
    let rust_lines: Vec<usize> = self_lines
        .iter()
        .copied()
        .filter(|&i| lines[i].get("engine").and_then(Json::as_str) == Some("rust"))
        .collect();
    let chosen = if rust_lines.is_empty() {
        &self_lines
    } else {
        &rust_lines
    };
    let selfs: Vec<&Json> = chosen
        .iter()
        .filter_map(|&i| lines[i].get("self"))
        .collect();
    let mem: Vec<f64> = selfs
        .iter()
        .filter_map(|s| match s.get("peakMb") {
            None | Some(Json::Null) => fin(s.get("rssMb")),
            p => fin(p),
        })
        .collect();
    let rss: Vec<f64> = selfs.iter().filter_map(|s| fin(s.get("rssMb"))).collect();
    let cpu_pct: Vec<f64> = selfs.iter().filter_map(|s| fin(s.get("cpuPct"))).collect();
    let amount = |i: usize, k: &str| fin(act(i).get(k)).unwrap_or(0.0);
    n.right = Some(won_once);
    n.wrong = Some(cleared_all - won_once);
    n.lowest_free = (!free.is_empty()).then(|| least(&free));
    n.freed_bytes = Some(
        won_removes
            .iter()
            .fold(0.0, |s, &i| s + amount(i, "freedBytes")),
    );
    n.freed_cpu = Some(
        js_round(
            ended_won
                .iter()
                .fold(0.0, |s, &i| s + amount(i, "freedCpuPct"))
                * 10.0,
        ) / 10.0,
    );
    n.freed_mb = Some(ended_won.iter().fold(0.0, |s, &i| s + amount(i, "freedMb")));
    n.ended = Some(ended_once.len());
    n.paused = Some(done.iter().filter(|&&i| kind(i) == "pause").count());
    n.removed = Some((removes, by_kind));
    n.alerts = Some((stays + lost.len(), stays, lost.len()));
    n.own = (!mem.is_empty()).then(|| SelfNumbers {
        peak_mb: most(&mem),
        median_mb: (!rss.is_empty()).then(|| median(&rss)),
        median_cpu: (!cpu_pct.is_empty()).then(|| js_round(median(&cpu_pct) * 100.0) / 100.0),
        mean_cpu: (!cpu_pct.is_empty())
            .then(|| js_round(cpu_pct.iter().sum::<f64>() / cpu_pct.len() as f64 * 100.0) / 100.0),
        peak_cpu: (!cpu_pct.is_empty()).then(|| most(&cpu_pct)),
    });
    n.canaries = Some(Canaries {
        runs: canary_runs.len(),
        planted: canary_runs
            .iter()
            .filter_map(|c| fin(c.get("planted")))
            .sum(),
        lost: lost.iter().sum(),
    });
    n
}

/// The after numbers as text, one number a line.
pub fn format_after(n: &After, mac: Option<&str>) -> String {
    let days = js_round((n.to - n.from) / DAY_MS * 10.0) / 10.0;
    let head = [
        format!(
            "Swarm Janitor{}, from its engine log",
            mac.map_or(String::new(), |m| format!(" on {m}"))
        ),
        format!(
            "Window: {} to {} ({} days)",
            stamp(n.from),
            stamp(n.to),
            num(days)
        ),
        format!(
            "Engine log covers: {}",
            coverage_text(n.covered_days, n.covered_hours, days)
        ),
    ];
    if !n.covered {
        let mut l = head.to_vec();
        l.push(no_history("the engine log", n.first_at, n.to, "has"));
        return l.join("\n") + "\n";
    }
    let mut kinds: Vec<&(String, usize)> = n.removed.iter().flat_map(|r| r.1.iter()).collect();
    kinds.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let kinds: Vec<String> = kinds.iter().map(|(k, c)| format!("{k} {c}")).collect();
    let removed = n.removed.as_ref().map_or(UNKNOWN.to_string(), |r| {
        format!(
            "{}{}",
            r.0,
            if kinds.is_empty() {
                String::new()
            } else {
                format!(" ({})", kinds.join(", "))
            }
        )
    });
    let freed_mb = n.freed_mb.filter(|m| *m != 0.0).map_or(String::new(), |m| {
        format!(" (and {} of memory from ended processes)", gb(m * MB))
    });
    let count = |v: Option<usize>| known(&v, |x| x.to_string());
    let own_mem = n.own.as_ref().map_or(UNKNOWN.to_string(), |s| {
        format!(
            "highest {} MB, median {} MB",
            num(s.peak_mb),
            known(&s.median_mb, |m| num(*m))
        )
    });
    let own_cpu = match &n.own {
        Some(SelfNumbers {
            mean_cpu: Some(mean),
            peak_cpu: Some(peak),
            ..
        }) => format!(
            "mean {}% of one core, highest minute {}%",
            num(*mean),
            num(*peak)
        ),
        _ => UNKNOWN.to_string(),
    };
    let alerts = n.alerts.map_or(UNKNOWN.to_string(), |(t, s, c)| {
        format!("{t} (stays low or hot {s}, canary lost {c})")
    });
    let canaries = n.canaries.as_ref().map_or(UNKNOWN.to_string(), |c| {
        format!(
            "{} of {} planted in {} runs",
            c.lost,
            num(c.planted),
            c.runs
        )
    });
    let mut lines = head.to_vec();
    lines.extend([
        format!("Memory-hot spells: {}", spells_line(&n.memory)),
        format!("CPU-hot spells: {}", spells_line(&n.cpu)),
        format!("Lowest free disk: {}", known(&n.lowest_free, |b| gb(*b))),
        format!(
            "Space freed: {}{freed_mb}",
            known(&n.freed_bytes, |b| gb(*b))
        ),
        format!("Processes ended: {}", count(n.ended)),
        format!("Processes paused: {}", count(n.paused)),
        format!("Items removed: {removed}"),
        format!("Alerts sent: {alerts}"),
        format!("Own memory: {own_mem}"),
        format!("Own CPU: {own_cpu}"),
        format!("Canaries lost: {canaries}"),
    ]);
    if let Some(p) = n.partial {
        lines.push(format!(
            "Note: the engine log starts {}, so its numbers cover only that part of the window.",
            stamp(p)
        ));
    }
    lines.join("\n") + "\n"
}

fn opt(v: Option<f64>) -> String {
    v.map_or("null".into(), num)
}

fn opt_n(v: Option<usize>) -> String {
    v.map_or("null".into(), |x| x.to_string())
}

fn of_json(o: &Option<Of>) -> String {
    o.as_ref().map_or("null".into(), |o| {
        format!(
            "{{\"count\":{},\"longestSec\":{}}}",
            o.count,
            opt(o.longest_sec)
        )
    })
}

/// `JSON.stringify` of the numbers, in the key order of Node.
pub fn after_json(n: &After) -> String {
    let removed = n
        .removed
        .as_ref()
        .map_or("null".to_string(), |(total, by)| {
            let mut o = String::new();
            for (i, (k, c)) in by.iter().enumerate() {
                if i > 0 {
                    o.push(',');
                }
                json_string(k, &mut o);
                o.push_str(&format!(":{c}"));
            }
            format!("{{\"total\":{total},\"byKind\":{{{o}}}}}")
        });
    let alerts = n.alerts.map_or("null".to_string(), |(t, s, c)| {
        format!("{{\"total\":{t},\"stays\":{s},\"canary\":{c}}}")
    });
    let own = n.own.as_ref().map_or("null".to_string(), |s| {
        format!(
            "{{\"peakMb\":{},\"medianMb\":{},\"medianCpuPct\":{},\"meanCpuPct\":{},\"peakCpuPct\":{}}}",
            num(s.peak_mb),
            opt(s.median_mb),
            opt(s.median_cpu),
            opt(s.mean_cpu),
            opt(s.peak_cpu)
        )
    });
    let canaries = n.canaries.as_ref().map_or("null".to_string(), |c| {
        format!(
            "{{\"runs\":{},\"planted\":{},\"lost\":{}}}",
            c.runs,
            num(c.planted),
            c.lost
        )
    });
    // A window the log does not reach into has its own key order (`none` of `afterNumbers`).
    if !n.covered {
        return format!(
            "{{\"from\":{},\"to\":{},\"firstAt\":{},\"covered\":false,\"coveredDays\":0,\"coveredHours\":0,\"freedCpuPct\":null,\"right\":null,\"wrong\":null,\"memory\":null,\"cpu\":null,\"lowestFreeBytes\":null,\"freedBytes\":null,\"freedMb\":null,\"ended\":null,\"paused\":null,\"removed\":null,\"alerts\":null,\"self\":null,\"canaries\":null,\"partial\":null}}",
            num(n.from),
            num(n.to),
            opt(n.first_at)
        );
    }
    format!(
        "{{\"from\":{},\"to\":{},\"firstAt\":{},\"covered\":true,\"coveredDays\":{},\"coveredHours\":{},\"right\":{},\"wrong\":{},\"memory\":{},\"cpu\":{},\"lowestFreeBytes\":{},\"freedBytes\":{},\"freedCpuPct\":{},\"freedMb\":{},\"ended\":{},\"paused\":{},\"removed\":{removed},\"alerts\":{alerts},\"self\":{own},\"canaries\":{canaries},\"partial\":{}}}",
        num(n.from),
        num(n.to),
        opt(n.first_at),
        num(n.covered_days),
        n.covered_hours,
        opt_n(n.right),
        opt_n(n.wrong),
        of_json(&n.memory),
        of_json(&n.cpu),
        opt(n.lowest_free),
        opt(n.freed_bytes),
        opt(n.freed_cpu),
        opt(n.freed_mb),
        opt_n(n.ended),
        opt_n(n.paused),
        opt(n.partial)
    )
}

/// The windows from `--since` and `--to` (default now): the proof window and the 7 days before it.
pub type Windows = ((f64, f64), (f64, f64));

pub fn windows_of(args: &[String], now: f64) -> Result<Windows, &'static str> {
    let value = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
    };
    let since = value("--since").map_or(f64::NAN, |v| date_parse(v));
    if !since.is_finite() {
        return Err("report --since needs a date, such as 2026-12-21 or 2026-12-21T09:00:00-05:00");
    }
    let to = value("--to").map_or(now, |v| date_parse(v));
    if !to.is_finite() {
        return Err("--to needs a date, such as 2026-12-28");
    }
    if since >= to {
        return Err("--since must be before --to");
    }
    Ok(((since, to), (since - WINDOW_DAYS * DAY_MS, since)))
}
