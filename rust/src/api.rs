//! The engine's API in the Rust build: the same contract as `src/api.mjs` and `docs/api/openapi.json` (version 1.5.0),
//! JSON over HTTP on `api.sock` in the settings folder, mode 0600, no network port. The reads are GET and start no walk;
//! the one action, `POST /v1/run`, asks the loop for one normal pass.
//!
//! The loop serves it between its own steps and never on a thread of its own: the wait of each turn is one `poll` on the
//! socket (`sys/apisock.rs`), so an idle socket costs no processor time, and a walk serves it in each rest. The engine
//! that cleans owns the socket: this build opens it only while `settings.json` names rust and closes it when the setting
//! goes back to node, where the Node engine opens its own (`src/daemon.mjs`). Every answer is worked out from the files the
//! engine keeps (`status.json`, the logs, `report.json`, `history.jsonl`) when it is asked, and the answers of the log
//! reads are kept for as long as their files stay the same, so a dashboard that asks every few seconds costs little.

use crate::apilog::{self, Win, HOUR_MS};
use crate::json::{parse, Json};
use crate::log::iso;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The version of the written contract.
pub const API_VERSION: &str = "1.5.0";
const MINUTE_MS: i64 = 60_000;
const STATES: [&str; 4] = ["clearable", "backstop", "never", "kept"];
const WINDOWS: [(&str, i64); 4] = [
    ("6h", 6 * HOUR_MS),
    ("1d", 24 * HOUR_MS),
    ("1w", 7 * 24 * HOUR_MS),
    ("1mo", 30 * 24 * HOUR_MS),
];
const PERIODS: [(&str, i64); 3] = [
    ("hour", HOUR_MS),
    ("day", 24 * HOUR_MS),
    ("week", 7 * 24 * HOUR_MS),
];

/// Each folder rule's plain kind (`kind` of its file in `src/rules/`); a rule not listed is "other". A test of the Node
/// suite checks this list against the rule files.
pub const KIND_OF: [(&str, &str); 32] = [
    ("chrome-copies", "caches"),
    ("claude-vm-images", "caches"),
    ("closed-ticket-folders", "leftovers"),
    ("dead-test-runs", "tests"),
    ("dev-caches", "caches"),
    ("finished-board-runs", "leftovers"),
    ("gone-job-app", "leftovers"),
    ("gone-session-leftover", "leftovers"),
    ("idle-dev-server", "other"),
    ("idle-node-modules", "caches"),
    ("idle-simulator", "other"),
    ("idle-tool-servers", "other"),
    ("listed-run-folders", "leftovers"),
    ("lower-bulk-work", "other"),
    ("module-caches", "caches"),
    ("orphan-headless-browser", "other"),
    ("orphan-test-run", "tests"),
    ("pause-bulk-work", "other"),
    ("plain-copies", "worktrees"),
    ("playwright-browsers", "caches"),
    ("private-tmp-folders", "temp"),
    ("quiet-headless-job", "other"),
    ("rebuildable-folders", "caches"),
    ("resume-bulk-work", "other"),
    ("runaway-agent-command", "other"),
    ("session-scratch", "leftovers"),
    ("temp-clones", "temp"),
    ("temp-entries", "temp"),
    ("test-folders", "tests"),
    ("unconnected-tool-server", "other"),
    ("uv-cache-entries", "caches"),
    ("worktrees", "worktrees"),
];
/// The label of each plain kind (`src/kinds.mjs`).
pub const KIND_LABELS: [(&str, &str); 7] = [
    ("worktrees", "Old worktrees and copies"),
    ("leftovers", "Leftovers of finished sessions"),
    ("caches", "Caches and downloads that can be built again"),
    ("temp", "Temporary files"),
    ("tests", "Folders of finished test runs"),
    ("docker", "Docker images that can be pulled again"),
    ("other", "Other folders"),
];

fn kind_of(rule: &str) -> (&'static str, &'static str) {
    let key = match rule {
        "no-rule-folder" => "temp",
        "docker-images" => "docker",
        r => KIND_OF
            .iter()
            .find(|(n, _)| *n == r)
            .map_or("other", |(_, k)| k),
    };
    KIND_LABELS
        .iter()
        .find(|(k, _)| *k == key)
        .copied()
        .unwrap_or(("other", "Other folders"))
}

const EXPLAIN: [(&str, &str); 5] = [
    ("space", "Space won is the size of the folders Swarm Janitor removed in this period, each counted when it went. A folder that came back within a day is not counted. Per day is that total over the days the engine log covers."),
    ("diskFull", "Each minute the engine logs the lowest free disk. From each reading we take away all the space cleared since the start of the period. The first time that reaches zero is the date. When it never does, the line through the first and last readings is followed to zero. This assumes the leftovers would have stayed on the disk."),
    ("memory", "Memory won is the memory the processes that Swarm Janitor ended were holding when they ended. A process that started again within ten minutes is not counted."),
    ("hotTime", "Hot time is how long memory or CPU pressure stayed high, from the engine's own spell lines. Memory and CPU spells that overlap are counted once."),
    ("makerShare", "Each removal is logged with the company and the source that made it. The share is that maker's part of the space won; a maker nothing shows is listed as unknown."),
];

fn why_of(group: &str) -> &'static str {
    match group {
        "clearable" => "the judge lets it go now",
        "backstop" => "no owner is known and it changed lately: it goes once unchanged since the last restart or for the idle days",
        "never" => "protected, or not safe to touch: no rule clears it",
        _ => "kept for now: its owner is alive or unread, it is in use, it holds unsaved work, or its rule is off",
    }
}

// --- small JSON builders ---------------------------------------------------------------------------------------

fn s(v: &str) -> Json {
    Json::Str(v.to_string())
}
fn n(v: f64) -> Json {
    Json::Num(v)
}
fn on(v: Option<f64>) -> Json {
    v.filter(|x| x.is_finite()).map_or(Json::Null, Json::Num)
}
fn os(v: Option<&str>) -> Json {
    v.map_or(Json::Null, s)
}
fn obj(v: Vec<(&str, Json)>) -> Json {
    Json::Obj(v.into_iter().map(|(k, j)| (k.to_string(), j)).collect())
}
fn fin(v: Option<&Json>) -> Option<f64> {
    v.and_then(Json::as_f64).filter(|x| x.is_finite())
}
/// `Math.round(x * places) / places`.
fn round(x: f64, places: f64) -> f64 {
    ((x * places) + 0.5).floor() / places
}
/// The rows of a status file.
fn rows(status: &Option<Json>) -> impl Iterator<Item = &Json> {
    status
        .iter()
        .flat_map(|st| st.get("rows").into_iter().flat_map(|r| r.arr().iter()))
}
fn count_of(row: &Json, field: &str, state: &str) -> f64 {
    fin(row.get(field).and_then(|c| c.get(state))).unwrap_or(0.0)
}

/// A refused read: status, code, message.
struct Refused(u16, &'static str, String);

struct Query(Vec<(String, String)>);

impl Query {
    fn parse(q: &str) -> Query {
        Query(
            q.split('&')
                .filter(|p| !p.is_empty())
                .map(|p| match p.split_once('=') {
                    Some((k, v)) => (decode(k), decode(v)),
                    None => (decode(p), String::new()),
                })
                .collect(),
        )
    }
    fn get(&self, k: &str) -> Option<&str> {
        self.0.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }
    fn one_of(
        &self,
        name: &'static str,
        allowed: &[&str],
        fallback: &str,
    ) -> Result<String, Refused> {
        let v = self.get(name).unwrap_or(fallback);
        if allowed.contains(&v) {
            Ok(v.to_string())
        } else {
            Err(Refused(
                400,
                bad_code(name),
                format!("{name} is one of {}", allowed.join(", ")),
            ))
        }
    }
}

fn bad_code(name: &str) -> &'static str {
    match name {
        "by" => "bad-by",
        "group" => "bad-group",
        "period" => "bad-period",
        "hours" => "bad-hours",
        _ => "bad-query",
    }
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => match s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                Some(v) => {
                    out.push(v);
                    i += 3;
                }
                None => {
                    out.push(b'%');
                    i += 1;
                }
            },
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// JavaScript's `Number(text)`: an empty text is 0.
fn number(text: &str) -> Option<f64> {
    let t = text.trim();
    if t.is_empty() {
        return Some(0.0);
    }
    t.parse::<f64>().ok().filter(|v| v.is_finite())
}

struct Page {
    limit: usize,
    after: usize,
}

fn page_of(q: &Query) -> Result<Page, Refused> {
    let limit = q.get("limit").map_or(Some(50.0), number);
    let after = q.get("after").map_or(Some(0.0), number);
    let Some(limit) = limit.filter(|l| l.fract() == 0.0 && (1.0..=200.0).contains(l)) else {
        return Err(Refused(
            400,
            "bad-limit",
            "limit is a whole number from 1 to 200".to_string(),
        ));
    };
    let Some(after) = after.filter(|a| a.fract() == 0.0 && *a >= 0.0) else {
        return Err(Refused(
            400,
            "bad-after",
            "after is the next of the last page".to_string(),
        ));
    };
    Ok(Page {
        limit: limit as usize,
        after: after as usize,
    })
}

/// What one answer is: status, body and, for a 405, the method that is allowed.
pub struct Out {
    pub status: u16,
    pub body: String,
    pub allow: Option<&'static str>,
}

/// What the loop tells the API and the API tells the loop.
#[derive(Default)]
pub struct Live {
    pub hot: bool,
    pub pass_running: bool,
    pub run_pending: bool,
}

struct Data {
    data: Vec<(String, Json)>,
    page: Option<Paged>,
}

/// The list of a paged read: whole (the answer cuts the page), or already cut with its total and a hash of all of it.
enum Paged {
    Full(Vec<Json>),
    Cut {
        items: Vec<Json>,
        total: usize,
        fp: u64,
    },
}

fn data(v: Vec<(&str, Json)>) -> Data {
    Data {
        data: v.into_iter().map(|(k, j)| (k.to_string(), j)).collect(),
        page: None,
    }
}

fn stamp(p: &Path) -> String {
    use std::os::unix::fs::MetadataExt;
    match std::fs::metadata(p) {
        Ok(m) => format!(
            "{}:{}:{}",
            m.mtime() * 1_000_000_000 + m.mtime_nsec(),
            m.len(),
            m.ino()
        ),
        Err(_) => "none".to_string(),
    }
}

fn hash(text: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

type Kept = HashMap<&'static str, (String, Vec<(String, Json)>)>;

pub struct Api {
    dir: PathBuf,
    epoch: i64,
    counter: u64,
    cursors: HashMap<String, (u64, String)>,
    /// The kept answers of the log reads: route, then the files' stamps and the minute they were made for.
    kept: Kept,
    started_at: i64,
    samples: Vec<(i64, f64)>,
}

impl Api {
    pub fn new(dir: &Path, now: i64) -> Api {
        Api {
            dir: dir.to_path_buf(),
            epoch: now,
            counter: 0,
            cursors: HashMap::new(),
            kept: HashMap::new(),
            started_at: now,
            samples: Vec::new(),
        }
    }

    fn cursor_of(&mut self, name: &str, fingerprint: u64) -> String {
        if let Some((f, c)) = self.cursors.get(name) {
            if *f == fingerprint {
                return c.clone();
            }
        }
        self.counter += 1;
        let cursor = format!("{}-{}", self.epoch, self.counter);
        self.cursors
            .insert(name.to_string(), (fingerprint, cursor.clone()));
        cursor
    }

    /// One request: `method`, the target (path and query), the time and what the loop says.
    pub fn handle(&mut self, method: &str, target: &str, now: i64, live: &mut Live) -> Out {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let q = Query::parse(query);
        if path == "/v1/run" {
            return if method == "POST" {
                self.start(now, live)
            } else {
                refuse(405, "post-only", "starts a pass: POST", Some("POST"))
            };
        }
        if method != "GET" {
            return refuse(405, "read-only", "reads only: GET", Some("GET"));
        }
        match self.answer(path, &q, now, live) {
            Ok(body) => Out {
                status: 200,
                body,
                allow: None,
            },
            Err(Refused(status, code, message)) => refuse(status, code, &message, None),
        }
    }

    fn start(&mut self, now: i64, live: &mut Live) -> Out {
        let (status, result, started, waits, message) = if live.pass_running || live.run_pending {
            (
                409,
                "running",
                false,
                false,
                "A pass is running: nothing was started.",
            )
        } else if live.hot {
            live.run_pending = true;
            (
                202,
                "waits",
                false,
                true,
                "The Mac is too hot for a pass: it waits and starts when the Mac is cool.",
            )
        } else {
            live.run_pending = true;
            (202, "started", true, false, "A pass started now.")
        };
        let body = obj(vec![
            ("apiVersion", s(API_VERSION)),
            ("result", s(result)),
            ("started", Json::Bool(started)),
            ("waits", Json::Bool(waits)),
            ("message", s(message)),
            ("at", s(&iso(now))),
        ]);
        let mut text = String::new();
        body.write(&mut text);
        Out {
            status,
            body: text,
            allow: None,
        }
    }

    fn answer(&mut self, path: &str, q: &Query, now: i64, live: &Live) -> Result<String, Refused> {
        let name = match path {
            "/v1/state" => "state",
            "/v1/space" => "space",
            "/v1/items" => "items",
            "/v1/history" => "history",
            "/v1/totals" => "totals",
            "/v1/cleared" => "cleared",
            "/v1/scorecard" => "scorecard",
            "/v1/help" => "help",
            "/v1/plan" => "plan",
            "/v1/counts" => "counts",
            _ => return Err(Refused(404, "not-found", "no such read".to_string())),
        };
        let page = if matches!(
            name,
            "state" | "totals" | "scorecard" | "help" | "plan" | "counts"
        ) {
            None
        } else {
            Some(page_of(q)?)
        };
        let r = match name {
            "state" => self.state(now, live),
            "space" => self.space(q)?,
            "items" => self.items(q)?,
            "history" => self.history(q, now)?,
            "plan" => self.plan(),
            "counts" => self.counts(now),
            "scorecard" => self.scorecard(now),
            "help" => self.help(now),
            "cleared" => self.cleared(
                q,
                now,
                page.as_ref()
                    .ok_or_else(|| Refused(500, "failed", "no page".into()))?,
            )?,
            _ => self.totals(),
        };
        let mut fp = String::new();
        for (k, v) in &r.data {
            fp.push_str(k);
            v.write(&mut fp);
        }
        let mut list_fp = 0u64;
        match &r.page {
            Some(Paged::Full(list)) => {
                for v in list {
                    v.write(&mut fp);
                }
            }
            Some(Paged::Cut { fp: f, .. }) => list_fp = *f,
            None => {}
        }
        fp.push_str(&list_fp.to_string());
        let key = format!(
            "{name}?{}{}{}{}",
            q.get("by").unwrap_or(""),
            q.get("group").unwrap_or(""),
            q.get("period").unwrap_or(""),
            q.get("hours").unwrap_or("")
        );
        let cursor = self.cursor_of(&key, hash(&fp));
        if q.get("since") == Some(cursor.as_str()) {
            let mut o = String::new();
            obj(vec![
                ("apiVersion", s(API_VERSION)),
                ("cursor", s(&cursor)),
                ("changed", Json::Bool(false)),
            ])
            .write(&mut o);
            return Ok(o);
        }
        let mut members: Vec<(String, Json)> = vec![
            ("apiVersion".into(), s(API_VERSION)),
            ("cursor".into(), s(&cursor)),
            ("changed".into(), Json::Bool(true)),
            ("at".into(), s(&iso(now))),
        ];
        members.extend(r.data);
        if let (Some(list), Some(p)) = (r.page, page) {
            let (items, total) = match list {
                Paged::Full(list) => {
                    let total = list.len();
                    (
                        list.into_iter()
                            .skip(p.after)
                            .take(p.limit)
                            .collect::<Vec<Json>>(),
                        total,
                    )
                }
                Paged::Cut { items, total, .. } => (items, total),
            };
            let more = p.after + p.limit < total;
            members.push(("items".into(), Json::Arr(items)));
            members.push((
                "next".into(),
                if more {
                    s(&(p.after + p.limit).to_string())
                } else {
                    Json::Null
                },
            ));
            members.push(("total".into(), n(total as f64)));
        }
        let mut out = String::new();
        Json::Obj(members).write(&mut out);
        Ok(out)
    }

    fn status(&self) -> Option<Json> {
        parse(&std::fs::read_to_string(self.dir.join("status.json")).ok()?)
    }

    // --- the reads ---------------------------------------------------------------------------------------------

    fn state(&mut self, now: i64, live: &Live) -> Data {
        let r = crate::report::Reading::take();
        let cpu = crate::cpu_ms();
        // The share of one core over the last minute or more, and over the last hour (since the start in its first).
        self.samples.retain(|(t, _)| now - t <= HOUR_MS + MINUTE_MS);
        let pct = |from: Option<(i64, f64)>| {
            from.filter(|(t, _)| now > *t)
                .map(|(t, c)| round((cpu - c) / (now - t) as f64 * 100.0, 100.0))
        };
        let minute = self
            .samples
            .iter()
            .rev()
            .find(|(t, _)| now - t >= 30_000)
            .copied();
        let hour = self
            .samples
            .iter()
            .find(|(t, _)| now - t <= HOUR_MS)
            .copied();
        let (cpu_pct, hour_pct) = (pct(minute), pct(hour));
        if self.samples.last().is_none_or(|(t, _)| now - t >= 10_000) {
            self.samples.push((now, cpu));
        }
        let vol = crate::sys::volume_of(if cfg!(target_os = "macos") {
            "/System/Volumes/Data"
        } else {
            "/"
        });
        let free_pct = vol
            .filter(|v| v.1 > 0)
            .map(|(f, t)| round(f as f64 / t as f64 * 100.0, 10.0));
        let pressure = crate::pressure_level()
            .and_then(crate::readings::Pressure::from_level)
            .map(|p| p.name());
        data(vec![
            (
                "engine",
                obj(vec![
                    ("version", s(crate::consts::VERSION)),
                    ("commit", Json::Null),
                    ("startedAt", s(&iso(self.started_at))),
                    ("rssMb", n(round(r.footprint as f64 / 1_048_576.0, 100.0))),
                    ("cpuPct", on(cpu_pct)),
                    ("hourPct", on(hour_pct)),
                ]),
            ),
            ("verdict", s(if live.hot { "hot" } else { "cool" })),
            (
                "disk",
                obj(vec![
                    ("freeBytes", on(vol.map(|v| v.0 as f64))),
                    ("freePct", on(free_pct)),
                    ("low", Json::Bool(free_pct.is_some_and(|p| p < 20.0))),
                ]),
            ),
            ("memory", obj(vec![("pressure", os(pressure))])),
            ("cpu", obj(vec![("pct", Json::Null)])),
        ])
    }

    fn space(&self, q: &Query) -> Result<Data, Refused> {
        let by = q.one_of("by", &["agent", "session", "kind"], "agent")?;
        let status = self.status();
        // A group is its key and the counts, bytes and sized of each state.
        let mut groups: Vec<(String, [[f64; 4]; 3])> = Vec::new();
        for row in rows(&status) {
            let key = row
                .get(&by)
                .and_then(Json::as_str)
                .unwrap_or("unknown")
                .to_string();
            let i = match groups.iter().position(|(k, _)| *k == key) {
                Some(i) => i,
                None => {
                    groups.push((key, [[0.0; 4]; 3]));
                    groups.len() - 1
                }
            };
            for (j, st) in STATES.iter().enumerate() {
                for (m, field) in ["counts", "bytes", "sized"].iter().enumerate() {
                    groups[i].1[m][j] += count_of(row, field, st);
                }
            }
        }
        groups.sort_by(|a, b| a.0.cmp(&b.0));
        let list = groups
            .into_iter()
            .map(|(key, m)| {
                let part = |i: usize| {
                    Json::Obj(
                        STATES
                            .iter()
                            .enumerate()
                            .map(|(j, st)| (st.to_string(), n(m[i][j])))
                            .collect(),
                    )
                };
                obj(vec![
                    ("key", s(&key)),
                    ("counts", part(0)),
                    ("bytes", part(1)),
                    ("sized", part(2)),
                ])
            })
            .collect();
        let walked = status
            .as_ref()
            .and_then(|st| st.get("at"))
            .cloned()
            .unwrap_or(Json::Null);
        let mut d = data(vec![("by", s(&by)), ("walkedAt", walked)]);
        d.page = Some(Paged::Full(list));
        Ok(d)
    }

    fn items(&self, q: &Query) -> Result<Data, Refused> {
        let group = q.one_of("group", &STATES, "clearable")?;
        let status = self.status();
        let mut list = Vec::new();
        let mut omitted = 0.0;
        for row in rows(&status) {
            let paths = row.get(&group).map_or(&[][..], Json::arr);
            for (i, path) in paths.iter().enumerate() {
                let why = row
                    .get("why")
                    .and_then(|w| w.get(&group))
                    .and_then(|w| w.arr().get(i))
                    .and_then(Json::as_f64);
                let reason = why
                    .and_then(|k| row.get("reasons").and_then(|r| r.arr().get(k as usize)))
                    .and_then(Json::as_str)
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| why_of(&group));
                let mut m = vec![
                    ("path", path.clone()),
                    ("agent", row.get("agent").cloned().unwrap_or(Json::Null)),
                    ("session", row.get("session").cloned().unwrap_or(Json::Null)),
                ];
                if let Some(k) = row.get("kind") {
                    m.push(("kind", k.clone()));
                }
                m.push(("reason", s(reason)));
                list.push(obj(m));
            }
            omitted += (count_of(row, "counts", &group) - paths.len() as f64).max(0.0);
        }
        let walked = status
            .as_ref()
            .and_then(|st| st.get("at"))
            .cloned()
            .unwrap_or(Json::Null);
        let mut d = data(vec![
            ("group", s(&group)),
            ("omitted", n(omitted)),
            ("walkedAt", walked),
        ]);
        d.page = Some(Paged::Full(list));
        Ok(d)
    }

    fn history(&self, q: &Query, now: i64) -> Result<Data, Refused> {
        let by = q.one_of("by", &["hour", "maker"], "hour")?;
        let hours = match q.get("hours") {
            None => 24.0,
            Some(h) => number(h).unwrap_or(f64::NAN),
        };
        if !(hours.fract() == 0.0 && (1.0..=720.0).contains(&hours)) {
            return Err(Refused(
                400,
                "bad-hours",
                "hours is a whole number from 1 to 720".to_string(),
            ));
        }
        let from = now.div_euclid(HOUR_MS) * HOUR_MS - (hours as i64 - 1) * HOUR_MS;
        let mut sums: Vec<(String, f64, f64)> = Vec::new();
        for name in ["history.jsonl.1", "history.jsonl"] {
            let Ok(text) = std::fs::read_to_string(self.dir.join(name)) else {
                continue;
            };
            for line in text.lines() {
                let Some(v) = parse(line) else { continue };
                let Some(at) = v
                    .get("at")
                    .and_then(Json::as_str)
                    .and_then(crate::cli::parse_iso)
                else {
                    continue;
                };
                let Some(Json::Obj(rules)) = v.get("rules") else {
                    continue;
                };
                if at < from {
                    continue;
                }
                for (rule, r) in rules {
                    let key = if by == "hour" {
                        iso(at.div_euclid(HOUR_MS) * HOUR_MS)
                    } else {
                        rule.clone()
                    };
                    let c = fin(r.get("candidates")).unwrap_or(0.0).max(0.0);
                    let g = fin(r.get("goes")).unwrap_or(0.0).max(0.0);
                    match sums.iter_mut().find(|x| x.0 == key) {
                        Some(x) => {
                            x.1 += c;
                            x.2 += g;
                        }
                        None => sums.push((key, c, g)),
                    }
                }
            }
        }
        sums.sort_by(|a, b| a.0.cmp(&b.0));
        let list = sums
            .into_iter()
            .map(|(k, c, g)| obj(vec![(&by, s(&k)), ("candidates", n(c)), ("goes", n(g))]))
            .collect();
        let mut d = data(vec![("by", s(&by)), ("hours", n(hours))]);
        d.page = Some(Paged::Full(list));
        Ok(d)
    }

    fn plan(&self) -> Data {
        let status = self.status();
        let mut kinds: Vec<(&str, &str, f64, f64, f64)> = Vec::new();
        for row in rows(&status) {
            let things = count_of(row, "counts", "clearable");
            if things == 0.0 {
                continue;
            }
            let (kind, label) = kind_of(row.get("kind").and_then(Json::as_str).unwrap_or(""));
            let i = match kinds.iter().position(|k| k.0 == kind) {
                Some(i) => i,
                None => {
                    kinds.push((kind, label, 0.0, 0.0, 0.0));
                    kinds.len() - 1
                }
            };
            kinds[i].2 += things;
            kinds[i].3 += count_of(row, "bytes", "clearable");
            kinds[i].4 += count_of(row, "sized", "clearable");
        }
        kinds.sort_by(|a, b| a.0.cmp(b.0));
        let things: f64 = kinds.iter().map(|k| k.2).sum();
        let bytes: f64 = kinds.iter().map(|k| k.3).sum();
        let sized: f64 = kinds.iter().map(|k| k.4).sum();
        let list = kinds
            .iter()
            .map(|k| {
                obj(vec![
                    ("kind", s(k.0)),
                    ("label", s(k.1)),
                    ("things", n(k.2)),
                    ("bytes", n(k.3)),
                    ("sized", n(k.4)),
                ])
            })
            .collect();
        data(vec![
            (
                "madeAt",
                status
                    .as_ref()
                    .and_then(|st| st.get("at"))
                    .cloned()
                    .unwrap_or(Json::Null),
            ),
            ("things", n(things)),
            ("bytes", n(bytes)),
            ("sized", n(sized)),
            ("kinds", Json::Arr(list)),
        ])
    }

    fn totals(&self) -> Data {
        let saved = std::fs::read_to_string(self.dir.join("report.json"))
            .ok()
            .and_then(|t| parse(&t));
        let mut acts: Vec<(String, f64, f64, f64)> =
            match saved.as_ref().and_then(|v| v.get("acts")) {
                Some(Json::Obj(m)) => m
                    .iter()
                    .map(|(rule, a)| {
                        (
                            rule.clone(),
                            fin(a.get("count")).unwrap_or(0.0),
                            fin(a.get("freedBytes")).unwrap_or(0.0),
                            fin(a.get("freedMb")).unwrap_or(0.0),
                        )
                    })
                    .collect(),
                _ => Vec::new(),
            };
        acts.sort_by(|a, b| a.0.cmp(&b.0));
        let total = acts
            .iter()
            .fold((0.0, 0.0, 0.0), |t, a| (t.0 + a.1, t.1 + a.2, t.2 + a.3));
        let since = fin(saved.as_ref().and_then(|v| v.get("dayFrom")))
            .map_or(Json::Null, |d| s(&iso(d as i64)));
        data(vec![
            ("since", since),
            (
                "acts",
                Json::Arr(
                    acts.iter()
                        .map(|a| {
                            obj(vec![
                                ("rule", s(&a.0)),
                                ("count", n(a.1)),
                                ("freedBytes", n(a.2)),
                                ("freedMb", n(a.3)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "total",
                obj(vec![
                    ("count", n(total.0)),
                    ("freedBytes", n(total.1)),
                    ("freedMb", n(total.2)),
                ]),
            ),
        ])
    }

    /// The stamps of the files a log read depends on, and the minute.
    fn log_key(&self, now: i64) -> String {
        let files = [
            "engine.log",
            "engine.log.1",
            "rust.log",
            "rust.log.1",
            "status.json",
        ];
        let mut k = files
            .iter()
            .map(|f| stamp(&self.dir.join(f)))
            .collect::<Vec<_>>()
            .join("|");
        k.push_str(&format!("|{}", now.div_euclid(MINUTE_MS)));
        k
    }

    fn kept_or(
        &mut self,
        route: &'static str,
        now: i64,
        make: impl FnOnce(&Api) -> Vec<(String, Json)>,
    ) -> Data {
        let key = self.log_key(now);
        if let Some((k, d)) = self.kept.get(route) {
            if *k == key {
                return Data {
                    data: d.clone(),
                    page: None,
                };
            }
        }
        let d = make(self);
        self.kept.insert(route, (key, d.clone()));
        Data {
            data: d,
            page: None,
        }
    }

    fn counts(&mut self, now: i64) -> Data {
        self.kept_or("counts", now, |a| {
            let status = a.status();
            // An agent is a session an owner reader knew: it runs while a folder of it is kept for its live owner; it has
            // stopped and is not cleared yet while none is and a folder of it still waits to go.
            let mut sessions: Vec<(String, f64, f64)> = Vec::new();
            for row in rows(&status) {
                let Some(session) = row.get("session").filter(|x| !matches!(x, Json::Null)) else {
                    continue;
                };
                let key = format!(
                    "{}|{}",
                    row.get("agent").map_or("null".to_string(), Json::render),
                    session.render()
                );
                let i = match sessions.iter().position(|x| x.0 == key) {
                    Some(i) => i,
                    None => {
                        sessions.push((key, 0.0, 0.0));
                        sessions.len() - 1
                    }
                };
                sessions[i].1 += fin(row.get("alive")).unwrap_or(0.0);
                sessions[i].2 +=
                    count_of(row, "counts", "clearable") + count_of(row, "counts", "backstop");
            }
            let running = sessions.iter().filter(|x| x.1 > 0.0).count();
            let stopped = sessions.iter().filter(|x| x.1 <= 0.0 && x.2 > 0.0).count();
            let froms: Vec<i64> = PERIODS.iter().map(|(_, ms)| now - ms).collect();
            let counted = apilog::count_acts(&a.dir, &froms, now);
            let periods: Vec<(&str, f64, f64)> = PERIODS
                .iter()
                .zip(&counted)
                .map(|((p, _), c)| (*p, c.0, c.1))
                .collect();
            vec![
                (
                    "agents".into(),
                    obj(vec![
                        ("running", n(running as f64)),
                        ("stopped", n(stopped as f64)),
                        (
                            "walkedAt",
                            status
                                .as_ref()
                                .and_then(|st| st.get("at"))
                                .cloned()
                                .unwrap_or(Json::Null),
                        ),
                    ]),
                ),
                (
                    "periods".into(),
                    Json::Arr(
                        periods
                            .iter()
                            .map(|p| {
                                obj(vec![
                                    ("period", s(p.0)),
                                    ("cleared", n(p.1)),
                                    ("steppedIn", n(p.2)),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ]
        })
    }

    fn windows(now: i64) -> Vec<Win> {
        let to = now.div_euclid(MINUTE_MS) * MINUTE_MS;
        WINDOWS
            .iter()
            .map(|(_, ms)| Win { from: to - ms, to })
            .collect()
    }

    fn scorecard(&mut self, now: i64) -> Data {
        self.kept_or("scorecard", now, |a| {
            let wins = Api::windows(now);
            let log = apilog::read(&a.dir, &wins);
            let status = a.status();
            let walked = status
                .as_ref()
                .and_then(|st| st.get("at"))
                .and_then(Json::as_str)
                .and_then(crate::cli::parse_iso);
            let mut out = Vec::new();
            for (i, ((name, _), w)) in WINDOWS.iter().zip(&wins).enumerate() {
                let r = apilog::after(&log, i, *w);
                let mut numbers: Vec<(&str, Json)> = [
                    "right",
                    "wrong",
                    "missed",
                    "unclassifiedGb",
                    "unclassifiedRule",
                    "diskFreedBytes",
                    "memoryFreedMb",
                    "cpuFreed",
                    "ownMemoryMb",
                    "ownCpuPct",
                    "processesStopped",
                    "stepIns",
                    "hotTimes",
                ]
                .iter()
                .map(|k| (*k, Json::Null))
                .collect();
                let mut set = |k: &str, v: Json| {
                    if let Some(x) = numbers.iter_mut().find(|x| x.0 == k) {
                        x.1 = v;
                    }
                };
                if r.covered {
                    set("right", n(r.right));
                    set("wrong", n(r.wrong));
                    set("diskFreedBytes", n(r.freed_bytes));
                    set("memoryFreedMb", n(r.freed_mb));
                    set("cpuFreed", n(r.freed_cpu));
                    set("ownMemoryMb", on(r.median_mb));
                    set("ownCpuPct", on(r.median_cpu));
                    set("processesStopped", n(r.ended));
                    set("stepIns", n(r.ended + r.paused + r.removed));
                    set("hotTimes", n(r.spells));
                    if walked.is_some_and(|t| t >= w.from && t <= w.to) {
                        let (missed, gb) = walk_numbers(&status);
                        set("missed", n(missed));
                        set("unclassifiedGb", on(gb.map(|g| g.0)));
                        set(
                            "unclassifiedRule",
                            gb.map_or(Json::Null, |g| {
                                s(if g.1 { "measured" } else { "estimated" })
                            }),
                        );
                    }
                }
                let hot = if r.covered {
                    Json::Arr(
                        r.hot
                            .iter()
                            .map(|p| {
                                obj(vec![
                                    ("kind", s(p.kind)),
                                    ("start", s(&iso(p.start))),
                                    ("end", s(&iso(p.end))),
                                    ("seconds", n(p.seconds as f64)),
                                ])
                            })
                            .collect(),
                    )
                } else {
                    Json::Null
                };
                out.push(obj(vec![
                    ("window", s(name)),
                    ("from", s(&iso(w.from))),
                    ("to", s(&iso(w.to))),
                    ("numbers", obj(numbers)),
                    ("hot", hot),
                ]));
            }
            vec![("windows".into(), Json::Arr(out))]
        })
    }

    fn help(&mut self, now: i64) -> Data {
        self.kept_or("help", now, |a| {
            let wins = Api::windows(now);
            let log = apilog::read(&a.dir, &wins);
            let mut out = Vec::new();
            for (i, ((name, _), w)) in WINDOWS.iter().zip(&wins).enumerate() {
                let r = apilog::after(&log, i, *w);
                let mut m: Vec<(&str, Json)> = vec![
                    ("window", s(name)),
                    ("from", s(&iso(w.from))),
                    ("to", s(&iso(w.to))),
                ];
                if !r.covered {
                    m.extend([
                        ("covered", Json::Bool(false)),
                        ("space", Json::Null),
                        ("diskFull", Json::Null),
                        ("memory", Json::Null),
                        ("hot", Json::Null),
                        ("makers", Json::Null),
                    ]);
                    out.push(obj(m));
                    continue;
                }
                let hot = apilog::hot_seconds(&r, *w);
                let days = r.hours as f64 / 24.0;
                let points = apilog::disk_points(&log, *w);
                let disk_full = if points.is_empty() {
                    Json::Null
                } else {
                    match apilog::disk_full(&points) {
                        Some((t, kind)) => obj(vec![("at", s(&iso(t))), ("kind", s(kind))]),
                        None => obj(vec![("at", Json::Null), ("kind", Json::Null)]),
                    }
                };
                let shares = |company: bool| match apilog::shares(&log, *w, company) {
                    Some(l) => Json::Arr(
                        l.iter()
                            .map(|(name, bytes, share)| {
                                obj(vec![
                                    ("name", s(name)),
                                    ("bytes", n(*bytes)),
                                    ("share", n(*share)),
                                ])
                            })
                            .collect(),
                    ),
                    None => Json::Null,
                };
                m.extend([
                    ("covered", Json::Bool(true)),
                    (
                        "space",
                        obj(vec![
                            ("bytes", n(r.freed_bytes)),
                            (
                                "perDayBytes",
                                if days > 0.0 {
                                    n(round(r.freed_bytes / days, 1.0))
                                } else {
                                    Json::Null
                                },
                            ),
                        ]),
                    ),
                    ("diskFull", disk_full),
                    ("memory", obj(vec![("mb", n(r.freed_mb))])),
                    (
                        "hot",
                        obj(vec![
                            ("seconds", n(hot as f64)),
                            ("hours", n(round(hot as f64 / 3600.0, 10.0))),
                        ]),
                    ),
                    (
                        "makers",
                        obj(vec![
                            ("companies", shares(true)),
                            ("sources", shares(false)),
                        ]),
                    ),
                ]);
                out.push(obj(m));
            }
            vec![
                ("windows".into(), Json::Arr(out)),
                (
                    "explain".into(),
                    Json::Obj(EXPLAIN.iter().map(|(k, v)| (k.to_string(), s(v))).collect()),
                ),
            ]
        })
    }

    fn cleared(&self, q: &Query, now: i64, page: &Page) -> Result<Data, Refused> {
        let period = q.one_of("period", &["today", "7d", "30d", "all"], "7d")?;
        let days = match period.as_str() {
            "all" => 400,
            "30d" => 30,
            _ => 7,
        };
        let from = (now - days * 24 * HOUR_MS).div_euclid(HOUR_MS);
        let to = now.div_euclid(HOUR_MS);
        let today = iso(now)[..10].to_string();
        let keep = |hour: i64| period != "today" || iso(hour * HOUR_MS).starts_with(&today);
        let (names, mut lines, disk) = apilog::cleared_lines(&self.dir, from, to, &keep);
        lines.sort_by_key(|r| r.0);
        // The hash of the whole list is what a reader's cursor follows; only the page asked for is built as JSON.
        let mut fp = String::new();
        for (hour, k, count, bytes, mb) in &lines {
            fp.push_str(&format!("{hour},{k:?},{count},{bytes},{mb};"));
        }
        let part = |i: u16| {
            let v = names.get(i as usize).map_or("unknown", String::as_str);
            if v == "unknown" {
                Json::Null
            } else {
                s(v)
            }
        };
        let items: Vec<Json> = lines
            .iter()
            .skip(page.after)
            .take(page.limit)
            .map(|(hour, k, count, bytes, mb)| {
                obj(vec![
                    ("at", s(&iso(hour * HOUR_MS))),
                    ("outcome", s("cleared")),
                    ("count", n(*count)),
                    ("bytes", n(*bytes)),
                    ("memoryMb", n(*mb)),
                    ("app", part(k[0])),
                    ("type", part(k[2])),
                    ("source", part(k[3])),
                    ("company", part(k[1])),
                    ("agent", part(k[4])),
                    ("session", part(k[5])),
                    ("rule", part(k[6])),
                    ("what", Json::Null),
                    ("reason", Json::Null),
                ])
            })
            .collect();
        let points = disk
            .iter()
            .map(|(h, b)| obj(vec![("at", s(&iso(h * HOUR_MS))), ("freeBytes", n(*b))]))
            .collect();
        let mut d = data(vec![("period", s(&period)), ("disk", Json::Arr(points))]);
        d.page = Some(Paged::Cut {
            items,
            total: lines.len(),
            fp: hash(&fp),
        });
        Ok(d)
    }
}

/// `missed` and `unclassifiedGb` of the last walk (`walkNumbers`): the gigabytes and whether they are measured (every
/// folder sized) or an estimate (the mean of the sized folders times the folders found); none sized gives no number.
fn walk_numbers(status: &Option<Json>) -> (f64, Option<(f64, bool)>) {
    let (mut missed, mut bytes, mut sized, mut found) = (0.0, 0.0, 0.0, 0.0);
    for row in rows(status) {
        missed += count_of(row, "counts", "clearable");
        for st in &STATES[1..] {
            bytes += count_of(row, "bytes", st);
            sized += count_of(row, "sized", st);
            found += count_of(row, "counts", st);
        }
    }
    let gb = (sized > 0.0 && found > 0.0).then(|| {
        let measured = sized >= found;
        let total = if measured {
            bytes
        } else {
            bytes / sized * found
        };
        (round(total / 1e9, 100.0), measured)
    });
    (missed, gb)
}

fn refuse(status: u16, code: &str, message: &str, allow: Option<&'static str>) -> Out {
    let mut body = String::new();
    obj(vec![(
        "error",
        obj(vec![("code", s(code)), ("message", s(message))]),
    )])
    .write(&mut body);
    Out {
        status,
        body,
        allow,
    }
}

fn reason_of(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        _ => "Error",
    }
}

// --- the socket in the loop ------------------------------------------------------------------------------------

struct Server {
    api: Api,
    dir: PathBuf,
    sock: Option<crate::sys::apisock::Sock>,
    checked_at: i64,
}

thread_local! {
    static SERVER: RefCell<Option<Server>> = const { RefCell::new(None) };
    static LIVE: RefCell<Live> = RefCell::new(Live::default());
}

/// Starts serving for the settings folder `dir`: the loop calls it once. The socket opens when `settings.json` names rust.
pub fn attach(dir: &Path) {
    SERVER.with(|cell| {
        *cell.borrow_mut() = Some(Server {
            api: Api::new(dir, crate::log::now_ms()),
            dir: dir.to_path_buf(),
            sock: None,
            checked_at: 0,
        });
    });
}

/// Tells the API whether the Mac is hot (a pass waits then).
pub fn note_hot(hot: bool) {
    LIVE.with(|l| l.borrow_mut().hot = hot);
}

/// Tells the API a pass runs, or has ended.
pub fn note_pass(running: bool) {
    LIVE.with(|l| l.borrow_mut().pass_running = running);
}

/// Whether a client asked for a pass that has not started: true once, and only while the Mac is cool.
pub fn take_run() -> bool {
    LIVE.with(|l| {
        let mut l = l.borrow_mut();
        if l.run_pending && !l.hot {
            l.run_pending = false;
            true
        } else {
            false
        }
    })
}

fn respond(api: &mut Api, mut c: std::os::unix::net::UnixStream, live: &mut Live) {
    let _ = c.set_read_timeout(Some(Duration::from_millis(300)));
    let _ = c.set_write_timeout(Some(Duration::from_millis(500)));
    let mut buf = [0u8; 4096];
    let mut got = 0;
    while got < buf.len() {
        match c.read(&mut buf[got..]) {
            Ok(0) | Err(_) => break,
            Ok(k) => got += k,
        }
        if buf[..got].windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let head = String::from_utf8_lossy(&buf[..got]);
    let mut parts = head.lines().next().unwrap_or("").split(' ');
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let out = if method.is_empty() || !target.starts_with('/') {
        refuse(400, "bad-request", "not a request", None)
    } else {
        api.handle(method, target, crate::log::now_ms(), live)
    };
    let allow = out
        .allow
        .map_or(String::new(), |a| format!("allow: {a}\r\n"));
    let text = format!(
        "HTTP/1.1 {} {}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n{allow}connection: close\r\n\r\n{}",
        out.status,
        reason_of(out.status),
        out.body.len(),
        out.body
    );
    let _ = c.write_all(text.as_bytes());
}

/// Waits up to `wait` and answers every client that comes in that time. With no socket (the setting names node, or no
/// folder is attached) it only sleeps, as the loop did before.
pub fn serve(wait: Duration) {
    let started = std::time::Instant::now();
    let opened = SERVER.with(|cell| {
        let mut cell = cell.borrow_mut();
        let Some(srv) = cell.as_mut() else {
            return false;
        };
        let now = crate::log::now_ms();
        if now - srv.checked_at >= 1000 || now < srv.checked_at {
            srv.checked_at = now;
            let rust =
                crate::engineswitch::read_engine(&srv.dir) == crate::engineswitch::Engine::Rust;
            if !rust {
                if let Some(sock) = srv.sock.take() {
                    sock.close();
                }
            } else if srv.sock.as_ref().is_some_and(|k| !k.ours()) {
                // Another engine took the file: this one is no longer on it, and removes nothing.
                srv.sock = None;
            }
            if rust && srv.sock.is_none() {
                srv.sock = crate::sys::apisock::bind(&srv.dir.join("api.sock")).ok();
            }
        }
        srv.sock.is_some()
    });
    if !opened {
        std::thread::sleep(wait);
        return;
    }
    loop {
        let left = wait.saturating_sub(started.elapsed());
        let ms = left.as_millis().min(i32::MAX as u128) as i32;
        let ready = SERVER.with(|cell| {
            cell.borrow()
                .as_ref()
                .and_then(|srv| srv.sock.as_ref())
                .map(|k| k.wait(ms))
        });
        match ready {
            Some(true) => SERVER.with(|cell| {
                let mut cell = cell.borrow_mut();
                let Some(srv) = cell.as_mut() else { return };
                let Some(sock) = srv.sock.as_ref() else {
                    return;
                };
                // At most a few clients a wait, so a busy reader never holds the loop.
                for _ in 0..4 {
                    let Some(c) = sock.accept() else { break };
                    LIVE.with(|l| respond(&mut srv.api, c, &mut l.borrow_mut()));
                }
            }),
            Some(false) => {}
            None => {
                std::thread::sleep(left);
                return;
            }
        }
        if started.elapsed() >= wait {
            return;
        }
    }
}

/// The most the API's reads add to the engine's footprint at their worst (`docs/rust.md`, "Memory and CPU budget").
pub const READ_BUDGET_BYTES: u64 = 2 * 1024 * 1024;

/// As `serve`, for a rest inside a walk: the reads are answered only while the footprint leaves the whole budget of a read
/// under the 5 MB bar, so a read never lifts the peak of a walk. A walk that holds more waits; the turn that follows answers.
pub fn serve_if_room(wait: Duration) {
    let room = crate::footprint_bytes()
        .is_none_or(|(now, _)| now + READ_BUDGET_BYTES <= crate::consts::MEMORY_BAR_BYTES);
    if room {
        serve(wait);
    } else {
        std::thread::sleep(wait);
    }
}

/// Closes the socket (the loop ends).
pub fn detach() {
    SERVER.with(|cell| {
        if let Some(srv) = cell.borrow_mut().take() {
            if let Some(sock) = srv.sock {
                sock.close();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "sj-api-{}-{}",
            std::process::id(),
            crate::log::now_ms()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_read_answers_with_a_cursor_and_the_same_cursor_gives_unchanged() {
        let d = dir();
        let mut api = Api::new(&d, 1_000);
        let mut live = Live::default();
        let a = api.handle("GET", "/v1/plan", 2_000, &mut live);
        assert_eq!(a.status, 200);
        let v = parse(&a.body).unwrap();
        let cursor = v.get("cursor").and_then(Json::as_str).unwrap().to_string();
        assert_eq!(
            v.get("apiVersion").and_then(Json::as_str),
            Some(API_VERSION)
        );
        let b = api.handle("GET", &format!("/v1/plan?since={cursor}"), 3_000, &mut live);
        assert_eq!(
            parse(&b.body)
                .unwrap()
                .get("changed")
                .and_then(Json::as_bool),
            Some(false)
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_bad_limit_a_wrong_method_and_an_unknown_path_are_refused() {
        let d = dir();
        let mut api = Api::new(&d, 0);
        let mut live = Live::default();
        assert_eq!(
            api.handle("GET", "/v1/space?limit=0", 1, &mut live).status,
            400
        );
        assert_eq!(
            api.handle("GET", "/v1/space?limit=201", 1, &mut live)
                .status,
            400
        );
        assert_eq!(
            api.handle("POST", "/v1/space", 1, &mut live).allow,
            Some("GET")
        );
        assert_eq!(
            api.handle("GET", "/v1/run", 1, &mut live).allow,
            Some("POST")
        );
        assert_eq!(api.handle("GET", "/v1/nothing", 1, &mut live).status, 404);
        assert_eq!(
            api.handle("GET", "/v1/space?by=bad", 1, &mut live).status,
            400
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_run_starts_once_waits_when_hot_and_refuses_a_second() {
        let d = dir();
        let mut api = Api::new(&d, 0);
        let mut live = Live::default();
        let first = api.handle("POST", "/v1/run", 1, &mut live);
        assert_eq!(first.status, 202);
        assert!(first.body.contains("\"result\":\"started\""));
        assert_eq!(api.handle("POST", "/v1/run", 2, &mut live).status, 409);
        live.run_pending = false;
        live.hot = true;
        assert!(api
            .handle("POST", "/v1/run", 3, &mut live)
            .body
            .contains("\"result\":\"waits\""));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn every_kind_the_list_gives_has_a_label() {
        for (_, k) in KIND_OF {
            assert!(KIND_LABELS.iter().any(|(n, _)| *n == k), "{k}");
        }
    }
}
