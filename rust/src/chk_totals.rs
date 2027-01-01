//! Port of two hourly checks of `src/totals.mjs`: `checkHours` (the `history-hour` lines) and `checkSplits` (the
//! `split` lines). `run(dir, now, ["history-hours"])` adds the acts of the kept act file (`acts.jsonl`) up again for each
//! full hour of the last 48, fills the hours the day files (`totals/<day>.json.gz`) hold nothing for, compares each
//! full hour with what was kept and appends `{"at","check":"history-hour","case":"<hour>","ok"}` to `results.jsonl`.
//! The first run seeds the act file from the engine log and writes `acts-start.json`; the hour in which the file
//! starts is partial and is filled but not checked. A wrong hour is written once with `ok` false, rewritten from the
//! act file, then written again with `ok` true. `run(dir, now, ["splits"])` sums the cleared lines of the day files by
//! each of the seven splits over the full hours the engine log holds and appends `{"at","check":"split","case","ok"}`.
//! Every line goes through `fullpass::append_line`; the day files, `acts.jsonl` and `acts-start.json` are rewritten
//! through `replace`. The day files are gzip: read with the inflate below, written with fixed-code deflate (std only).
//! Not ported: the removal of day files older than 400 days (the Rust engine removes no file, `tests/no_harm.rs`).

use crate::before::date_parse;
use crate::cli::parse_iso;
use crate::fullpass::append_line;
use crate::json::{parse, Json};
use crate::log::{iso, json_string};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

const UNKNOWN: &str = "unknown";
const BIG: usize = 5;
const DIMS: [&str; 6] = ["app", "company", "type", "source", "agent", "session"];
const HOUR_MS: f64 = 3_600_000.0;
const DAY_MS: f64 = 24.0 * HOUR_MS;
const ACTS_KEEP_MS: f64 = 60.0 * DAY_MS;
const CHECK_HOURS: f64 = 48.0;
const KEEP_DAYS: f64 = 400.0;
/// The splits of the dashboard, each a field of a cleared line.
pub const SPLITS: [&str; 7] = [
    "app", "type", "source", "company", "agent", "session", "rule",
];

// --- small JavaScript rules ------------------------------------------------------------------------------------

/// `Boolean(v)` of JavaScript (a missing value is false).
fn truthy(v: Option<&Json>) -> bool {
    match v {
        None | Some(Json::Null) => false,
        Some(Json::Bool(b)) => *b,
        Some(Json::Num(n)) => *n != 0.0 && !n.is_nan(),
        Some(Json::Str(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `num` of totals.mjs: a finite number above 0, else 0.
fn num(v: Option<&Json>) -> f64 {
    match v {
        Some(Json::Num(n)) if n.is_finite() && *n > 0.0 => *n,
        _ => 0.0,
    }
}

/// A value used in `+` as JavaScript does for the shapes a day file holds (null is 0, a missing value is NaN).
fn plus_value(v: Option<&Json>) -> f64 {
    match v {
        Some(Json::Num(n)) => *n,
        Some(Json::Null) => 0.0,
        Some(Json::Bool(b)) => f64::from(u8::from(*b)),
        _ => f64::NAN,
    }
}

/// `Date.parse(v)` for a text value; NaN for anything else.
fn parse_at(v: Option<&Json>) -> f64 {
    match v {
        Some(Json::Str(s)) => date_parse(s),
        _ => f64::NAN,
    }
}

/// A number as `String(n)` and `JSON.stringify` write it.
fn js_num(n: f64) -> String {
    let mut s = String::new();
    Json::Num(n).write(&mut s);
    s
}

fn js_str(s: &str) -> String {
    let mut out = String::new();
    json_string(s, &mut out);
    out
}

/// The UTC hour of a time in ms, as `2026-12-27T14`.
pub fn hour_of(ms: f64) -> String {
    iso(ms as i64)[..13].to_string()
}

fn hour_start(hour: &str) -> Option<f64> {
    parse_iso(&format!("{hour}:00:00Z")).map(|t| t as f64)
}

fn day_of(hour: &str) -> &str {
    hour.get(..10).unwrap_or(hour)
}

/// The keys of an object in the order `JSON.stringify` writes them: whole-number keys first, by value, then the rest
/// in the order they were set.
fn js_key_order(keys: &mut Vec<String>) {
    let index = |k: &str| -> Option<u32> {
        let v: u32 = k.parse().ok()?;
        (v.to_string() == k && v != u32::MAX).then_some(v)
    };
    let mut ints: Vec<(u32, String)> = Vec::new();
    let mut rest = Vec::new();
    for k in keys.drain(..) {
        match index(&k) {
            Some(v) => ints.push((v, k)),
            None => rest.push(k),
        }
    }
    ints.sort_by_key(|(v, _)| *v);
    keys.extend(ints.into_iter().map(|(_, k)| k));
    keys.extend(rest);
}

// --- an ordered map, as a JavaScript Map -----------------------------------------------------------------------

/// A map that keeps the order its keys were first set in, as a JavaScript `Map`.
#[derive(Debug, Clone)]
pub struct Ordered<V> {
    items: Vec<(String, V)>,
    index: HashMap<String, usize>,
}

impl<V> Default for Ordered<V> {
    fn default() -> Self {
        Ordered {
            items: Vec::new(),
            index: HashMap::new(),
        }
    }
}

impl<V> Ordered<V> {
    pub fn get(&self, key: &str) -> Option<&V> {
        self.index.get(key).map(|&i| &self.items[i].1)
    }
    pub fn has(&self, key: &str) -> bool {
        self.index.contains_key(key)
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    /// Sets `key` to `v`; a key already there keeps its place.
    pub fn set(&mut self, key: String, v: V) {
        match self.index.get(&key) {
            Some(&i) => self.items[i].1 = v,
            None => {
                self.index.insert(key.clone(), self.items.len());
                self.items.push((key, v));
            }
        }
    }
    fn entry(&mut self, key: &str, make: impl FnOnce() -> V) -> &mut V {
        let i = match self.index.get(key) {
            Some(&i) => i,
            None => {
                self.index.insert(key.to_string(), self.items.len());
                self.items.push((key.to_string(), make()));
                self.items.len() - 1
            }
        };
        &mut self.items[i].1
    }
    pub fn iter(&self) -> impl Iterator<Item = (&String, &V)> {
        self.items.iter().map(|(k, v)| (k, v))
    }
}

/// One combination of an hour: its seven parts and its numbers (count, bytes, mb, kept).
#[derive(Debug, Clone)]
pub struct Row {
    pub dims: Vec<String>,
    pub n: Vec<f64>,
}

/// One hour: its rows by combination, its largest items and its free-disk reading.
#[derive(Debug, Clone, Default)]
pub struct Hour {
    pub rows: Ordered<Row>,
    pub big: Vec<Json>,
    pub free: Option<f64>,
}

/// Hours by their UTC hour text.
pub type Hours = Ordered<Hour>;

// --- adding acts -----------------------------------------------------------------------------------------------

/// `addAct`: adds one act record to its hour of `hours`.
pub fn add_act(hours: &mut Hours, at: f64, record: &Json) {
    let hour = hour_of(at);
    let h = hours.entry(&hour, Hour::default);
    let m = record.get("maker");
    let mut dims: Vec<String> = DIMS
        .iter()
        .map(|k| match m.and_then(|m| m.get(k)) {
            Some(Json::Str(s)) if !s.is_empty() => s.clone(),
            _ => UNKNOWN.to_string(),
        })
        .collect();
    dims.push(match record.get("rule") {
        None | Some(Json::Null) => UNKNOWN.to_string(),
        Some(Json::Str(s)) => s.clone(),
        Some(v) => v.render(),
    });
    let key = dims.join("\u{0}");
    let app = dims[0].clone();
    let rule = dims[6].clone();
    let row = h.rows.entry(&key, || Row {
        dims,
        n: vec![0.0; 4],
    });
    if !truthy(record.get("done")) {
        row.n[3] += 1.0;
        return;
    }
    let bytes = num(record.get("freedBytes"));
    let mb = num(record.get("freedMb"));
    row.n[0] += 1.0;
    row.n[1] += bytes;
    row.n[2] += mb;
    if bytes != 0.0 || mb != 0.0 {
        let mut item = vec![("at".to_string(), Json::Str(iso(at as i64)))];
        if let Some(a) = record.get("act") {
            item.push(("act".to_string(), a.clone()));
        }
        let target = match record.get("target") {
            None | Some(Json::Null) => String::new(),
            Some(Json::Str(s)) => s.clone(),
            Some(Json::Num(n)) => js_num(*n),
            Some(Json::Bool(b)) => b.to_string(),
            Some(_) => String::new(),
        };
        item.extend([
            ("target".to_string(), Json::Str(target)),
            ("rule".to_string(), Json::Str(rule)),
            ("app".to_string(), Json::Str(app)),
            ("bytes".to_string(), Json::Num(bytes)),
            ("mb".to_string(), Json::Num(mb)),
        ]);
        h.big.push(Json::Obj(item));
        if h.big.len() > BIG * 4 {
            trim_big(h);
        }
    }
}

/// Keeps the `BIG` largest by space and the `BIG` largest by memory.
fn trim_big(h: &mut Hour) {
    let field = |j: &Json, k: &str| j.get(k).and_then(Json::as_f64).unwrap_or(0.0);
    let order = |k: &str| {
        let mut ix: Vec<usize> = (0..h.big.len()).collect();
        ix.sort_by(|&a, &b| {
            (field(&h.big[b], k) - field(&h.big[a], k))
                .partial_cmp(&0.0)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        ix.truncate(BIG);
        ix
    };
    let mut keep = order("bytes");
    for i in order("mb") {
        if !keep.contains(&i) {
            keep.push(i);
        }
    }
    h.big = keep
        .into_iter()
        .map(|i| h.big[i].clone())
        .filter(|x| field(x, "bytes") != 0.0 || field(x, "mb") != 0.0)
        .collect();
}

/// `foldActs`: the hours of act lines (`{ at, act }` objects, in any order).
pub fn fold_acts<'a>(lines: impl IntoIterator<Item = &'a Json>) -> Hours {
    let mut hours = Hours::default();
    for line in lines {
        let at = parse_at(line.get("at"));
        if let Some(act) = line.get("act").filter(|a| a.is_object()) {
            if at.is_finite() {
                add_act(&mut hours, at, act);
            }
        }
    }
    for (_, h) in hours.items.iter_mut() {
        trim_big(h);
    }
    hours
}

/// The rows of one hour as sorted `(key, "n,n,n,n")` pairs, so two hours compare as plain data.
fn signature(h: Option<&Hour>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    if let Some(h) = h {
        for (key, r) in h.rows.iter() {
            if r.n.iter().any(|v| *v != 0.0 && !v.is_nan()) {
                let text = r.n.iter().map(|v| js_num(*v)).collect::<Vec<_>>().join(",");
                out.push((key.clone(), text));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

// --- gzip ------------------------------------------------------------------------------------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, t) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 == 1 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *t = c;
    }
    let mut c = !0u32;
    for &b in data {
        c = table[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// The largest day file this reader inflates.
const MAX_INFLATED: usize = 256 * 1024 * 1024;

struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
    buf: u32,
    cnt: u32,
}

impl Bits<'_> {
    fn take(&mut self, n: u32) -> Option<u32> {
        let mut v = self.buf;
        while self.cnt < n {
            let b = *self.d.get(self.pos)?;
            self.pos += 1;
            v |= u32::from(b) << self.cnt;
            self.cnt += 8;
        }
        self.buf = if n == 32 { 0 } else { v >> n };
        self.cnt -= n;
        Some(v & ((1u32 << n) - 1))
    }
}

struct Huff {
    count: [u16; 16],
    symbol: Vec<u16>,
}

impl Huff {
    fn new(lengths: &[u8]) -> Huff {
        let mut count = [0u16; 16];
        for &l in lengths {
            count[l as usize] += 1;
        }
        let mut offs = [0u16; 16];
        for i in 1..15 {
            offs[i + 1] = offs[i] + count[i];
        }
        let mut symbol = vec![0u16; lengths.len()];
        for (s, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbol[offs[l as usize] as usize] = s as u16;
                offs[l as usize] += 1;
            }
        }
        Huff { count, symbol }
    }

    fn decode(&self, b: &mut Bits) -> Option<u16> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= b.take(1)? as i32;
            let count = i32::from(self.count[len]);
            if code - count < first {
                return self.symbol.get((index + (code - first)) as usize).copied();
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        None
    }
}

fn codes(b: &mut Bits, out: &mut Vec<u8>, lit: &Huff, dist: &Huff) -> Option<()> {
    loop {
        let sym = lit.decode(b)? as usize;
        if sym < 256 {
            out.push(sym as u8);
        } else if sym == 256 {
            return Some(());
        } else {
            let s = sym - 257;
            if s >= 29 {
                return None;
            }
            let len = LEN_BASE[s] as usize + b.take(u32::from(LEN_EXTRA[s]))? as usize;
            let d = dist.decode(b)? as usize;
            if d >= 30 {
                return None;
            }
            let back = DIST_BASE[d] as usize + b.take(u32::from(DIST_EXTRA[d]))? as usize;
            if back > out.len() {
                return None;
            }
            for _ in 0..len {
                out.push(out[out.len() - back]);
            }
        }
        if out.len() > MAX_INFLATED {
            return None;
        }
    }
}

/// Inflates raw deflate blocks from `start`; gives the bytes and the place after the last block.
fn inflate_raw(data: &[u8], start: usize) -> Option<(Vec<u8>, usize)> {
    let mut b = Bits {
        d: data,
        pos: start,
        buf: 0,
        cnt: 0,
    };
    let mut out = Vec::new();
    loop {
        let last = b.take(1)?;
        match b.take(2)? {
            0 => {
                b.buf = 0;
                b.cnt = 0;
                let head = data.get(b.pos..b.pos + 4)?;
                let len = usize::from(head[0]) | usize::from(head[1]) << 8;
                let nlen = usize::from(head[2]) | usize::from(head[3]) << 8;
                if len != (!nlen & 0xffff) {
                    return None;
                }
                b.pos += 4;
                out.extend_from_slice(data.get(b.pos..b.pos + len)?);
                b.pos += len;
            }
            1 => {
                let mut l = [8u8; 288];
                l[144..256].fill(9);
                l[256..280].fill(7);
                codes(&mut b, &mut out, &Huff::new(&l), &Huff::new(&[5u8; 30]))?;
            }
            2 => {
                let nlen = b.take(5)? as usize + 257;
                let ndist = b.take(5)? as usize + 1;
                let ncode = b.take(4)? as usize + 4;
                if nlen > 286 || ndist > 30 {
                    return None;
                }
                const ORDER: [usize; 19] = [
                    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
                ];
                let mut cl = [0u8; 19];
                for &o in ORDER.iter().take(ncode) {
                    cl[o] = b.take(3)? as u8;
                }
                let clh = Huff::new(&cl);
                let mut lens = vec![0u8; nlen + ndist];
                let mut i = 0;
                while i < nlen + ndist {
                    let sym = clh.decode(&mut b)?;
                    if sym < 16 {
                        lens[i] = sym as u8;
                        i += 1;
                    } else {
                        let (prev, rep) = match sym {
                            16 => (*lens.get(i.checked_sub(1)?)?, 3 + b.take(2)? as usize),
                            17 => (0, 3 + b.take(3)? as usize),
                            _ => (0, 11 + b.take(7)? as usize),
                        };
                        if i + rep > nlen + ndist {
                            return None;
                        }
                        lens[i..i + rep].fill(prev);
                        i += rep;
                    }
                }
                codes(
                    &mut b,
                    &mut out,
                    &Huff::new(&lens[..nlen]),
                    &Huff::new(&lens[nlen..]),
                )?;
            }
            _ => return None,
        }
        if out.len() > MAX_INFLATED {
            return None;
        }
        if last == 1 {
            return Some((out, b.pos));
        }
    }
}

/// The bytes of a gzip file (one member; its CRC and size are checked). `None` for anything else.
pub fn gunzip(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 18 || data[0] != 0x1f || data[1] != 0x8b || data[2] != 8 {
        return None;
    }
    let flags = data[3];
    let mut p = 10;
    if flags & 4 != 0 {
        let n = usize::from(*data.get(p)?) | usize::from(*data.get(p + 1)?) << 8;
        p += 2 + n;
    }
    for bit in [8u8, 16] {
        if flags & bit != 0 {
            p += data.get(p..)?.iter().position(|&c| c == 0)? + 1;
        }
    }
    if flags & 2 != 0 {
        p += 2;
    }
    let (out, end) = inflate_raw(data, p)?;
    let tail = data.get(end..end + 8)?;
    let crc = u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]);
    let size = u32::from_le_bytes([tail[4], tail[5], tail[6], tail[7]]);
    (crc == crc32(&out) && size == out.len() as u32).then_some(out)
}

struct BitWriter {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl BitWriter {
    fn put(&mut self, v: u32, bits: u32) {
        self.acc |= u64::from(v) << self.n;
        self.n += bits;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }
    /// A Huffman code, which deflate stores from its highest bit.
    fn code(&mut self, code: u32, len: u32) {
        let mut r = 0;
        for i in 0..len {
            r |= ((code >> i) & 1) << (len - 1 - i);
        }
        self.put(r, len);
    }
    fn lit(&mut self, sym: u32) {
        match sym {
            0..=143 => self.code(0x30 + sym, 8),
            144..=255 => self.code(0x190 + sym - 144, 9),
            256..=279 => self.code(sym - 256, 7),
            _ => self.code(0xc0 + sym - 280, 8),
        }
    }
}

/// Gzip with one fixed-code deflate block and a greedy match of the last 32 KB.
pub fn gzip(data: &[u8]) -> Vec<u8> {
    let mut w = BitWriter {
        out: vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3],
        acc: 0,
        n: 0,
    };
    w.put(1, 1);
    w.put(1, 2);
    const HASH: usize = 1 << 15;
    let mut table = vec![usize::MAX; HASH];
    let hash = |i: usize| {
        let v = u32::from(data[i]) << 16 | u32::from(data[i + 1]) << 8 | u32::from(data[i + 2]);
        (v.wrapping_mul(2_654_435_761) >> 17) as usize & (HASH - 1)
    };
    let mut i = 0;
    while i < data.len() {
        let mut len = 0;
        let mut dist = 0;
        if i + 3 <= data.len() {
            let h = hash(i);
            let cand = table[h];
            table[h] = i;
            if cand != usize::MAX && i - cand <= 32_768 {
                let max = (data.len() - i).min(258);
                let mut l = 0;
                while l < max && data[cand + l] == data[i + l] {
                    l += 1;
                }
                if l >= 3 {
                    len = l;
                    dist = i - cand;
                }
            }
        }
        if len == 0 {
            w.lit(u32::from(data[i]));
            i += 1;
            continue;
        }
        let s = LEN_BASE
            .iter()
            .rposition(|&b| b as usize <= len)
            .unwrap_or(0);
        w.lit(257 + s as u32);
        w.put((len - LEN_BASE[s] as usize) as u32, u32::from(LEN_EXTRA[s]));
        let d = DIST_BASE
            .iter()
            .rposition(|&b| b as usize <= dist)
            .unwrap_or(0);
        w.code(d as u32, 5);
        w.put(
            (dist - DIST_BASE[d] as usize) as u32,
            u32::from(DIST_EXTRA[d]),
        );
        for j in i + 1..(i + len).min(data.len().saturating_sub(2)) {
            table[hash(j)] = j;
        }
        i += len;
    }
    w.lit(256);
    if w.n > 0 {
        w.put(0, 8 - w.n);
    }
    let mut out = w.out;
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

// --- the files -------------------------------------------------------------------------------------------------

/// Every object line of a JSONL log and its older copy (`<file>.1`), oldest first.
fn read_jsonl(file: &Path) -> Vec<Json> {
    let mut old = file.as_os_str().to_os_string();
    old.push(".1");
    let mut out = Vec::new();
    for path in [PathBuf::from(old), file.to_path_buf()] {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        for line in String::from_utf8_lossy(&bytes).split('\n') {
            if line.is_empty() {
                continue;
            }
            if let Some(v) = parse(line).filter(Json::is_object) {
                out.push(v);
            }
        }
    }
    out
}

fn write_whole(path: &Path, bytes: &[u8]) -> bool {
    crate::replace::replace(path, |w| w.write_all(bytes)).is_ok()
}

fn day_file(dir: &Path, day: &str) -> PathBuf {
    dir.join("totals").join(format!("{day}.json.gz"))
}

/// One day file as its JSON object, or `None` when there is none or it cannot be read.
fn read_day_file(dir: &Path, day: &str) -> Option<Json> {
    let raw = std::fs::read(day_file(dir, day)).ok()?;
    let text = gunzip(&raw)?;
    let f = parse(&String::from_utf8_lossy(&text))?;
    let ok = f.get("v").and_then(Json::as_f64) == Some(1.0)
        && matches!(f.get("d"), Some(Json::Arr(_)))
        && truthy(f.get("h"));
    ok.then_some(f)
}

fn obj_keys(v: Option<&Json>) -> Vec<String> {
    match v {
        Some(Json::Obj(o)) => o.iter().map(|(k, _)| k.clone()).collect(),
        _ => Vec::new(),
    }
}

/// The parts of a stored row (`d[i]` for its first seven places), as JavaScript joins them.
fn decode_dims(f: &Json, r: &[Json]) -> Vec<String> {
    let d = f.get("d").map(Json::arr).unwrap_or(&[]);
    r.iter()
        .take(7)
        .map(|i| {
            i.as_int()
                .and_then(|i| usize::try_from(i).ok())
                .and_then(|i| d.get(i))
                .and_then(Json::as_str)
                .unwrap_or("")
                .to_string()
        })
        .collect()
}

/// The hours of one day file.
fn load_hours(dir: &Path, day: &str) -> Hours {
    let mut hours = Hours::default();
    let Some(f) = read_day_file(dir, day) else {
        return hours;
    };
    let mut keys = obj_keys(f.get("h"));
    for k in obj_keys(f.get("f")) {
        if !keys.contains(&k) {
            keys.push(k);
        }
    }
    for hh in keys {
        let mut h = Hour::default();
        for r in f
            .get("h")
            .and_then(|h| h.get(&hh))
            .map(Json::arr)
            .unwrap_or(&[])
        {
            let r = r.arr();
            let dims = decode_dims(&f, r);
            let n = r.iter().skip(7).map(|v| plus_value(Some(v))).collect();
            h.rows.set(dims.join("\u{0}"), Row { dims, n });
        }
        h.big = f
            .get("b")
            .and_then(|b| b.get(&hh))
            .map(|b| b.arr().to_vec())
            .unwrap_or_default();
        let free = num(f.get("f").and_then(|x| x.get(&hh)));
        h.free = (free != 0.0).then_some(free);
        hours.set(format!("{day}T{hh}"), h);
    }
    hours
}

fn object_text(mut pairs: Vec<(String, String)>) -> String {
    let mut keys: Vec<String> = pairs.iter().map(|(k, _)| k.clone()).collect();
    js_key_order(&mut keys);
    let mut out = String::from("{");
    for (i, k) in keys.iter().enumerate() {
        if let Some(p) = pairs.iter().position(|(pk, _)| pk == k) {
            let (key, value) = pairs.swap_remove(p);
            if i > 0 {
                out.push(',');
            }
            json_string(&key, &mut out);
            out.push(':');
            out.push_str(&value);
        }
    }
    out.push('}');
    out
}

/// Writes the hours of `day` as one file (a new file, then a rename). False when it could not write.
fn save_day(dir: &Path, day: &str, hours: &Hours) -> bool {
    let mut d: Vec<String> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut sorted: Vec<(&String, &Hour)> = hours.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let (mut h, mut b, mut fr) = (Vec::new(), Vec::new(), Vec::new());
    for (hour, v) in sorted {
        if day_of(hour) != day {
            continue;
        }
        let key = hour.get(11..).unwrap_or("").to_string();
        let rows: Vec<&Row> = v
            .rows
            .iter()
            .map(|(_, r)| r)
            .filter(|r| r.n.iter().any(|x| *x != 0.0 && !x.is_nan()))
            .collect();
        if let Some(free) = v.free {
            fr.push((key.clone(), js_num(free)));
        }
        if rows.is_empty() {
            continue;
        }
        let mut text = String::from("[");
        for (ri, r) in rows.iter().enumerate() {
            if ri > 0 {
                text.push(',');
            }
            let mut cells: Vec<String> = Vec::new();
            for s in &r.dims {
                let id = *index.entry(s.clone()).or_insert_with(|| {
                    d.push(s.clone());
                    d.len() - 1
                });
                cells.push(id.to_string());
            }
            cells.extend(r.n.iter().map(|x| js_num(*x)));
            text.push('[');
            text.push_str(&cells.join(","));
            text.push(']');
        }
        text.push(']');
        h.push((key.clone(), text));
        if !v.big.is_empty() {
            let mut t = String::new();
            Json::Arr(v.big.clone()).write(&mut t);
            b.push((key, t));
        }
    }
    let mut body = String::from("{\"v\":1,\"d\":[");
    for (i, s) in d.iter().enumerate() {
        if i > 0 {
            body.push(',');
        }
        json_string(s, &mut body);
    }
    body.push_str("],\"h\":");
    body.push_str(&object_text(h));
    body.push_str(",\"b\":");
    body.push_str(&object_text(b));
    body.push_str(",\"f\":");
    body.push_str(&object_text(fr));
    body.push('}');
    if std::fs::create_dir_all(dir.join("totals")).is_err() {
        return false;
    }
    write_whole(&day_file(dir, day), &gzip(body.as_bytes()))
}

/// `storeHours`: replaces the given hours of the store with `hours`, a day file at a time.
pub fn store_hours(dir: &Path, hours: &Hours) {
    let mut days: Vec<String> = Vec::new();
    for (hour, _) in hours.iter() {
        let day = day_of(hour).to_string();
        if !days.contains(&day) {
            days.push(day);
        }
    }
    for day in days {
        let mut all = load_hours(dir, &day);
        for (hour, v) in hours.iter() {
            if day_of(hour) == day {
                all.set(hour.clone(), v.clone());
            }
        }
        save_day(dir, &day, &all);
    }
}

/// One stored row of `readTotals`: its hour, its seven parts (`d[i]` as stored) and its four numbers.
struct StoredRow {
    hour: String,
    parts: Vec<Option<Json>>,
    n: [Option<Json>; 4],
}

/// The stored rows of the last `days` days, as `readTotals` reads them (days in order, hours sorted).
fn stored_rows(dir: &Path, days: f64, now: f64) -> Vec<StoredRow> {
    let from = hour_of(now - days * DAY_MS);
    let to = hour_of(now);
    let mut out = Vec::new();
    let Some(mut t) = parse_iso(&format!("{}T00:00:00Z", day_of(&from))).map(|t| t as f64) else {
        return out;
    };
    while t <= now {
        let day = iso(t as i64)[..10].to_string();
        t += DAY_MS;
        let Some(f) = read_day_file(dir, &day) else {
            continue;
        };
        let d = f.get("d").map(Json::arr).unwrap_or(&[]);
        let mut keys = obj_keys(f.get("h"));
        keys.sort();
        for hh in keys {
            let hour = format!("{day}T{hh}");
            if hour < from || hour > to {
                continue;
            }
            for r in f
                .get("h")
                .and_then(|h| h.get(&hh))
                .map(Json::arr)
                .unwrap_or(&[])
            {
                let r = r.arr();
                let parts = (0..7)
                    .map(|i| {
                        r.get(i)
                            .and_then(Json::as_int)
                            .and_then(|i| usize::try_from(i).ok())
                            .and_then(|i| d.get(i))
                            .cloned()
                    })
                    .collect();
                let n = [7, 8, 9, 10].map(|i| r.get(i).cloned());
                out.push(StoredRow {
                    hour: hour.clone(),
                    parts,
                    n,
                });
            }
        }
    }
    out
}

/// `readTotals(dir, { days, now }).total` as `[count, bytes, mb, kept]`.
pub fn read_total(dir: &Path, days: f64, now: f64) -> [f64; 4] {
    let mut total = [0.0; 4];
    for r in stored_rows(dir, days, now) {
        for (t, v) in total.iter_mut().zip(r.n.iter()) {
            *t += plus_value(v.as_ref());
        }
    }
    total
}

// --- the checks ------------------------------------------------------------------------------------------------

fn result_line(now: i64, check: &str, case: &str, ok: bool) -> String {
    format!(
        "{{\"at\":\"{}\",\"check\":\"{check}\",\"case\":{},\"ok\":{ok}}}\n",
        iso(now),
        js_str(case)
    )
}

/// The key of an act for the merge: its time and its slim form (`slimKey`).
fn slim_key(l: &Json) -> String {
    let at = match l.get("at") {
        // The time counts to the second (`slimKey`): the log stamps a line a few ms after the kept act file.
        Some(Json::Str(s)) => s.chars().take(19).collect(),
        _ => "undefined".to_string(),
    };
    let mut text = String::new();
    if let Some(a) = l.get("act") {
        slim_act(a).write(&mut text);
    }
    format!("{at}|{text}")
}

/// `mergeActs`: joins lists of act lines (oldest list first), an act that two lists hold counts once (the most any
/// one list holds of it), then sorts by time with the order kept for equal times.
pub fn merge_acts(lists: Vec<Vec<Json>>) -> Vec<Json> {
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut seen: Vec<(usize, Json, Vec<Json>)> = Vec::new();
    for list in lists {
        let mut mine: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for l in list {
            let key = slim_key(&l);
            let n = mine.entry(key.clone()).or_insert(0);
            *n += 1;
            let n = *n;
            match index.get(&key) {
                None => {
                    index.insert(key, seen.len());
                    seen.push((1, l, Vec::new()));
                }
                Some(&i) => {
                    if n > seen[i].0 {
                        seen[i].0 = n;
                        seen[i].2.push(l);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    for (_, line, extra) in seen {
        out.push(line);
        out.extend(extra);
    }
    out.sort_by(|a, b| {
        parse_at(a.get("at"))
            .partial_cmp(&parse_at(b.get("at")))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

/// What both logs hold: `lines` the act lines of `engine.log` and `rust.log` (one act in both counts once, oldest first),
/// `first_at` the time of the first line of either log, `first_acts` the first act time of each log that holds one,
/// `light` how many acts of the Rust log each hour holds, `held` the hours that any line of either log is in.
struct LogActs {
    lines: Vec<Json>,
    first_at: Option<f64>,
    first_acts: Vec<f64>,
    light: HashMap<String, f64>,
    held: std::collections::HashSet<String>,
}

fn read_logs(dir: &Path) -> LogActs {
    let node = read_jsonl(&dir.join("engine.log"));
    let light = read_jsonl(&dir.join("rust.log"));
    let mut held = std::collections::HashSet::new();
    let mut first: Option<f64> = None;
    for t in node
        .iter()
        .chain(light.iter())
        .map(|l| parse_at(l.get("at")))
        .filter(|t| t.is_finite())
    {
        held.insert(hour_of(t));
        first = Some(first.map_or(t, |m| m.min(t)));
    }
    let acts = |v: Vec<Json>| -> Vec<Json> {
        v.into_iter()
            .filter(|l| l.get("act").is_some_and(Json::is_object))
            .collect()
    };
    let node = acts(node);
    let light = acts(light);
    let mut count: HashMap<String, f64> = HashMap::new();
    for l in &light {
        let t = parse_at(l.get("at"));
        if t.is_finite() {
            *count.entry(hour_of(t)).or_insert(0.0) += 1.0;
        }
    }
    // The time of the first act of each log that holds one.
    let first_acts = [&node, &light]
        .iter()
        .filter_map(|v| {
            v.iter()
                .map(|l| parse_at(l.get("at")))
                .filter(|t| t.is_finite())
                .fold(None, |m: Option<f64>, t| Some(m.map_or(t, |m| m.min(t))))
        })
        .collect();
    LogActs {
        lines: merge_acts(vec![node, light]),
        first_at: first,
        first_acts,
        light: count,
        held,
    }
}

fn read_log_acts(dir: &Path) -> (Vec<Json>, Option<f64>, Vec<f64>) {
    let l = read_logs(dir);
    (l.lines, l.first_at, l.first_acts)
}

/// `checkSplits`: one `split` line for each split, or none while the engine log holds no full hour.
pub fn check_splits(dir: &Path, now_ms: i64) -> Vec<String> {
    let now = now_ms as f64;
    let (lines, first_at, first_acts) = read_log_acts(dir);
    let Some(first_at) = first_at else {
        return Vec::new();
    };
    let logged = fold_acts(&lines);
    // Every log that holds acts must cover the window: it starts at the first full hour after the latest first act.
    let anchor = first_acts.iter().copied().fold(f64::NAN, f64::max);
    let anchor = if anchor.is_finite() { anchor } else { first_at };
    let Some(first_start) = hour_start(&hour_of(anchor)) else {
        return Vec::new();
    };
    let from = hour_of(first_start + HOUR_MS);
    let to = hour_of(now - HOUR_MS);
    if from > to {
        return Vec::new();
    }
    let mut want = [0.0f64; 3];
    for (hour, h) in logged.iter() {
        if *hour < from || *hour > to {
            continue;
        }
        for (_, r) in h.rows.iter() {
            for (w, v) in want.iter_mut().zip(&r.n) {
                *w += v;
            }
        }
    }
    // The cleared lines of `clearedLines(dir, { period: "all" })`: parts in the order of `SPLITS`.
    let order = [0usize, 2, 3, 1, 4, 5, 6];
    let mut mine: Vec<(Vec<Option<String>>, [f64; 3])> = Vec::new();
    for r in stored_rows(dir, KEEP_DAYS, now) {
        // A stored hour that is no time makes `toISOString` throw: Node writes no line then.
        let Some(start) = hour_start(&r.hour) else {
            return Vec::new();
        };
        if !truthy(r.n[0].as_ref()) {
            continue;
        }
        let at = &iso(start as i64)[..13];
        if at < from.as_str() || at > to.as_str() {
            continue;
        }
        let parts = order
            .iter()
            .map(|&i| match r.parts.get(i).and_then(Option::as_ref) {
                Some(Json::Str(s)) if s != UNKNOWN => Some(s.clone()),
                _ => None,
            })
            .collect::<Vec<Option<String>>>();
        // A stopped program has no source, agent or session: the splits name that part "program".
        let mut parts = parts;
        if parts[1].as_deref() == Some("process") {
            for i in [2, 4, 5] {
                parts[i].get_or_insert_with(|| "program".to_string());
            }
        }
        let n = [0, 1, 2].map(|i| plus_value(r.n[i].as_ref()));
        mine.push((parts, n));
    }
    let mut written = Vec::new();
    for (si, split) in SPLITS.iter().enumerate() {
        let mut parts: Vec<(Option<String>, [f64; 3])> = Vec::new();
        for (p, n) in &mine {
            let key = &p[si];
            let at = match parts.iter().position(|(k, _)| k == key) {
                Some(i) => i,
                None => {
                    parts.push((key.clone(), [0.0; 3]));
                    parts.len() - 1
                }
            };
            for (s, v) in parts[at].1.iter_mut().zip(n) {
                *s += v;
            }
        }
        let mut sum = [0.0f64; 3];
        for (_, p) in &parts {
            for (s, v) in sum.iter_mut().zip(p) {
                *s += v;
            }
        }
        let known = parts.iter().any(|(k, _)| k.is_some());
        let ok = sum == want && (known || mine.is_empty());
        let mut line = result_line(now_ms, "split", split, ok);
        if sum != want {
            // A line whose sums differ line names both totals (count, bytes, mb), so a later failure shows its numbers.
            let [a, b, c] = sum.map(js_num);
            let [d, e, f] = want.map(js_num);
            line.truncate(line.trim_end().len() - 1);
            line.push_str(&format!(",\"sum\":[{a},{b},{c}],\"log\":[{d},{e},{f}]}}\n"));
        }
        append_line(dir, &line);
        written.push(line);
    }
    written
}

/// `slimAct`: the act as the kept act file holds it, never the target, the reason or a path.
fn slim_act(a: &Json) -> Json {
    let mut out = Vec::new();
    for k in ["act", "rule"] {
        if let Some(v) = a.get(k) {
            out.push((k.to_string(), v.clone()));
        }
    }
    let maker = DIMS
        .iter()
        .filter_map(|k| match a.get("maker").and_then(|m| m.get(k)) {
            Some(Json::Str(s)) if !s.is_empty() => Some((k.to_string(), Json::Str(s.clone()))),
            _ => None,
        })
        .collect();
    out.push(("maker".to_string(), Json::Obj(maker)));
    out.push(("done".to_string(), Json::Bool(truthy(a.get("done")))));
    for k in ["freedBytes", "freedMb"] {
        if let Some(v) = a.get(k) {
            out.push((k.to_string(), v.clone()));
        }
    }
    Json::Obj(out)
}

fn lines_text(objects: &[Json]) -> String {
    let mut text = String::new();
    for o in objects {
        o.write(&mut text);
        text.push('\n');
    }
    text
}

/// `actsStart`: the start of the kept act file, in ms. The first run seeds the file from the engine log.
fn acts_start(dir: &Path, now: f64) -> f64 {
    let start = dir.join("acts-start.json");
    let saved = std::fs::read(&start)
        .ok()
        .and_then(|b| parse(&String::from_utf8_lossy(&b)));
    if let Some(at) = saved
        .as_ref()
        .and_then(|s| s.get("at"))
        .and_then(Json::as_f64)
        .filter(|a| a.is_finite())
    {
        return at;
    }
    let (lines, first_at, _) = read_log_acts(dir);
    let acts = dir.join("acts.jsonl");
    let kept = read_jsonl(&acts);
    let at = match first_at {
        Some(f) => f,
        None => kept.first().map_or(now, |k| parse_at(k.get("at"))),
    };
    if let Some(first) = first_at {
        let mut all: Vec<Json> = kept
            .into_iter()
            .filter(|l| parse_at(l.get("at")) < first)
            .collect();
        for l in &lines {
            let mut o = Vec::new();
            if let Some(a) = l.get("at") {
                o.push(("at".to_string(), a.clone()));
            }
            o.push((
                "act".to_string(),
                slim_act(l.get("act").unwrap_or(&Json::Null)),
            ));
            all.push(Json::Obj(o));
        }
        write_whole(&acts, lines_text(&all).as_bytes());
    }
    let mut text = String::from("{\"at\":");
    Json::Num(at).write(&mut text);
    text.push_str("}\n");
    write_whole(&start, text.as_bytes());
    at
}

/// Drops the lines of the kept act file older than 60 days (the older copy is left alone).
fn prune_acts(dir: &Path, now: f64) {
    let file = dir.join("acts.jsonl");
    let Ok(bytes) = std::fs::read(&file) else {
        return;
    };
    let text = String::from_utf8_lossy(&bytes);
    let all: Vec<&str> = text.split('\n').filter(|l| !l.is_empty()).collect();
    let keep: Vec<&str> = all
        .iter()
        .copied()
        .filter(|l| {
            parse(l)
                .filter(Json::is_object)
                .is_some_and(|r| parse_at(r.get("at")) >= now - ACTS_KEEP_MS)
        })
        .collect();
    if keep.len() == all.len() {
        return;
    }
    let body = if keep.is_empty() {
        String::new()
    } else {
        format!("{}\n", keep.join("\n"))
    };
    write_whole(&file, body.as_bytes());
}

/// `checkHours`: one `history-hour` line for each full hour of the last 48 not yet written (and two for a wrong one).
pub fn check_hours(dir: &Path, now_ms: i64) -> Vec<String> {
    let now = now_ms as f64;
    let first_at = acts_start(dir, now);
    if !first_at.is_finite() {
        return Vec::new();
    }
    let current = hour_of(now);
    let first = hour_of(first_at);
    let window_start = hour_of(first_at.max(now - CHECK_HOURS * HOUR_MS));
    // The acts of both logs join the kept act file (one act in both counts once), so a roll of a log loses none.
    let mut logs = read_logs(dir);
    let kept_all = read_jsonl(&dir.join("acts.jsonl"));
    let slim_logs: Vec<Json> = logs
        .lines
        .iter()
        .map(|l| {
            let mut o = Vec::new();
            if let Some(a) = l.get("at") {
                o.push(("at".to_string(), a.clone()));
            }
            o.push((
                "act".to_string(),
                slim_act(l.get("act").unwrap_or(&Json::Null)),
            ));
            Json::Obj(o)
        })
        .collect();
    let kept_len = kept_all.len();
    let all = merge_acts(vec![kept_all, slim_logs]);
    if all.len() > kept_len {
        write_whole(&dir.join("acts.jsonl"), lines_text(&all).as_bytes());
    }
    let kept: Vec<Json> = all
        .into_iter()
        .filter(|l| match l.get("at") {
            Some(Json::Str(s)) => {
                let head: String = s.chars().take(13).collect();
                head >= window_start
            }
            _ => false,
        })
        .collect();
    for l in &kept {
        if let Some(Json::Str(s)) = l.get("at") {
            logs.held.insert(s.chars().take(13).collect());
        }
    }
    // The newest line of each hour, as the results file holds it.
    let mut lines: HashMap<String, Json> = HashMap::new();
    for r in read_jsonl(&dir.join("results.jsonl")) {
        if r.get("check").and_then(Json::as_str) == Some("history-hour") {
            if let Some(c) = r.get("case").and_then(Json::as_str) {
                lines.insert(c.to_string(), r.clone());
            }
        }
    }
    let logged = fold_acts(&kept);
    let mut days: HashMap<String, Hours> = HashMap::new();
    let mut fill = Hours::default();
    for (hour, h) in logged.iter() {
        let day = day_of(hour).to_string();
        let stored = days
            .entry(day.clone())
            .or_insert_with(|| load_hours(dir, &day));
        if !stored.has(hour) {
            fill.set(hour.clone(), h.clone());
        }
    }
    if !fill.is_empty() {
        store_hours(dir, &fill);
        days.clear();
    }
    let done = read_jsonl(&dir.join("results.jsonl"))
        .into_iter()
        .filter(|r| parse_at(r.get("at")) >= 0.0)
        .filter(|r| r.get("check").and_then(Json::as_str) == Some("history-hour"))
        .filter_map(|r| r.get("case").and_then(Json::as_str).map(str::to_string))
        .max();
    let mut written = Vec::new();
    let mut write = |hour: &str, ok: bool| {
        // An hour that no log holds is missing, never 0: its line says so and has no `light`.
        let mut line = result_line(now_ms, "history-hour", hour, ok);
        line.truncate(line.trim_end().len() - 1);
        if logs.held.contains(hour) {
            line.push_str(&format!(
                ",\"light\":{}}}\n",
                js_num(logs.light.get(hour).copied().unwrap_or(0.0))
            ));
        } else {
            line.push_str(",\"missing\":true}\n");
        }
        append_line(dir, &line);
        written.push(line);
    };
    let (Some(first_start), Some(window)) = (hour_start(&first), hour_start(&window_start)) else {
        return Vec::new();
    };
    let mut repair = Hours::default();
    let mut t = (first_start + HOUR_MS).max(window);
    while hour_of(t) < current {
        let hour = hour_of(t);
        t += HOUR_MS;
        let seen = done.as_ref().is_some_and(|d| hour <= *d);
        let day = day_of(&hour).to_string();
        let stored = days
            .entry(day.clone())
            .or_insert_with(|| load_hours(dir, &day));
        let same = signature(stored.get(&hour)) == signature(logged.get(&hour));
        // A line written before `light` existed is written again once, with it.
        let have = lines.get(&hour);
        let current_shape = match have {
            None => true,
            Some(h) => {
                h.get("missing") == Some(&Json::Bool(true))
                    || h.get("light")
                        .and_then(Json::as_f64)
                        .is_some_and(|n| n.fract() == 0.0)
            }
        };
        if same && seen && current_shape {
            continue;
        }
        if same {
            write(&hour, true);
        } else {
            if !seen {
                write(&hour, false);
            }
            repair.set(hour.clone(), logged.get(&hour).cloned().unwrap_or_default());
            write(&hour, true);
        }
    }
    if !repair.is_empty() {
        store_hours(dir, &repair);
    }
    prune_acts(dir, now);
    written
}

/// Does the whole job of one check: `args[0]` is `history-hours` or `splits`. Gives the lines appended to
/// `results.jsonl` (each ends in a newline); an unknown check writes nothing.
pub fn run(dir: &Path, now_ms: i64, args: &[String]) -> Vec<String> {
    match args.first().map(String::as_str) {
        Some("history-hours") => check_hours(dir, now_ms),
        Some("splits") => check_splits(dir, now_ms),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gzip_round_trips_through_its_own_inflate() {
        let mut text = String::new();
        for i in 0..4000 {
            text.push_str(&format!("[{},{},{},3,4,5,6,{}]", i % 7, i % 3, i, i * 37));
        }
        for data in [&b""[..], b"a", b"abcabcabcabcabc", text.as_bytes()] {
            let z = gzip(data);
            assert_eq!(gunzip(&z).unwrap(), data);
        }
        assert!(gzip(text.as_bytes()).len() < text.len() / 2);
    }

    #[test]
    fn gunzip_refuses_a_bad_checksum_and_a_cut_file() {
        let mut z = gzip(b"hello hello hello");
        assert!(gunzip(&z[..z.len() - 3]).is_none());
        let n = z.len();
        z[n - 8] ^= 1;
        assert!(gunzip(&z).is_none());
        assert!(gunzip(b"not gzip at all, not at all").is_none());
    }

    #[test]
    fn keys_go_in_the_order_json_stringify_writes() {
        let mut k: Vec<String> = ["00", "05", "10", "23", "11", "x"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        js_key_order(&mut k);
        assert_eq!(k, ["10", "11", "23", "00", "05", "x"]);
    }

    #[test]
    fn an_act_counts_once_and_a_refused_one_is_kept() {
        let mut hours = Hours::default();
        let a = parse(r#"{"act":"remove","rule":"r1","maker":{"app":"A","agent":""},"done":true,"freedBytes":10,"freedMb":0.5}"#).unwrap();
        let b = parse(r#"{"act":"end","maker":{"app":"A"},"done":false}"#).unwrap();
        add_act(&mut hours, 1000.0, &a);
        add_act(&mut hours, 2000.0, &b);
        let h = hours.get("1970-01-01T00").unwrap();
        assert_eq!(h.rows.len(), 2);
        let sig = signature(Some(h));
        assert_eq!(sig.len(), 2);
        assert!(sig.iter().any(|(_, v)| v == "1,10,0.5,0"));
        assert!(sig.iter().any(|(_, v)| v == "0,0,0,1"));
        assert_eq!(h.big.len(), 1);
        assert_eq!(
            slim_act(&a).render(),
            r#"{"act":"remove","rule":"r1","maker":{"app":"A"},"done":true,"freedBytes":10,"freedMb":0.5}"#
        );
    }

    #[test]
    fn only_the_largest_items_stay() {
        let mut hours = Hours::default();
        for i in 1..=30 {
            let a = parse(&format!(
                r#"{{"act":"remove","done":true,"freedBytes":{i},"freedMb":{}}}"#,
                31 - i
            ))
            .unwrap();
            add_act(&mut hours, 0.0, &a);
        }
        let h = hours.items.first_mut().map(|(_, h)| h).unwrap();
        trim_big(h);
        assert_eq!(h.big.len(), 10);
    }

    #[test]
    fn hours_print_as_iso_hours() {
        assert_eq!(hour_of(1_766_188_800_000.0), "2025-12-20T00");
        assert_eq!(hour_start("2025-12-20T00"), Some(1_766_188_800_000.0));
        assert_eq!(hour_start("2025-12-20Txx"), None);
    }
}
