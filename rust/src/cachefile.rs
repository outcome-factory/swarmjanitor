//! Reads and writes the Node engine's `cache.json` (`src/cache.mjs`, format 4): one line of everything but the
//! verdicts, then one line for each chunk of verdicts, `{ [parent folder]: { [name]: verdict } }`. This is the one
//! part of the crate that writes a file, and only `cache.json`, through a temporary file and a rename, so a reader
//! never sees half of it. A line is read at a time, so the file is never one string in memory. A missing, broken or
//! other-format file is no cache (`None`), as in Node.

use crate::cache::{HeldKeep, Hit, LookKeep, OwnKeep, Verdicts};
use crate::json::{self, parse, Json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Seek, Write};
use std::path::Path;

/// The format `cache.mjs` writes.
pub const FORMAT: f64 = 4.0;

/// A path as `cache.mjs` joins it: the name alone when the parent is `"\0"`.
fn joined(dir: &str, name: &str) -> String {
    if dir == "\0" {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// One cached verdict: a number is a look keep, `[n, until, hold?]` a keep held for a while, an object a keep of the
/// item's own with its print.
fn hit_of(v: &Json) -> Option<Hit> {
    match v {
        Json::Num(n) => Some(Hit::Look(*n as u32)),
        Json::Arr(a) => {
            let number = a.first()?.as_f64()? as u32;
            let until = a.get(1)?.as_f64()? as i64;
            let hold = a.get(2).and_then(Json::as_f64).map(|h| h as i64);
            Some(Hit::Held(HeldKeep {
                number,
                until,
                hold,
            }))
        }
        Json::Obj(fields) => Some(Hit::Own(OwnKeep {
            extra: fields
                .iter()
                .filter(|(k, _)| !matches!(k.as_str(), "keep" | "question" | "print" | "until"))
                .map(|(k, f)| (k.clone(), f.render()))
                .collect(),
            keep: v.get("keep")?.as_str()?.to_string(),
            question: v.get("question").and_then(Json::as_f64).unwrap_or(0.0) as u8,
            print: v.get("print")?.as_str()?.to_string(),
            until: v.get("until").and_then(Json::as_f64).unwrap_or(0.0) as i64,
        })),
        _ => None,
    }
}

/// The verdicts of the cache file at `file`. A verdict of a shape this port does not know is left out (it is asked
/// again, which only costs time).
pub fn read_verdicts(file: &Path) -> Option<Verdicts> {
    read_cache(file).map(|c| c.verdicts)
}

/// Reads a file a line at a time into one buffer that is kept from line to line, so each line does not allocate and grow
/// a string of its own (a line holds `CHUNK` verdicts, about 80 KB, and the freed strings of earlier lines would stay in
/// the heap). Ends as `BufRead::lines` does: a `\n` or `\r\n` is taken off.
struct LineBuf<R: BufRead> {
    from: R,
    buf: String,
}

impl<R: BufRead> LineBuf<R> {
    fn new(from: R) -> LineBuf<R> {
        LineBuf {
            from,
            buf: String::new(),
        }
    }

    /// The next line; `Ok(None)` at the end of the file.
    fn next_line(&mut self) -> std::io::Result<Option<&str>> {
        self.buf.clear();
        if self.from.read_line(&mut self.buf)? == 0 {
            return Ok(None);
        }
        if self.buf.ends_with('\n') {
            self.buf.pop();
            if self.buf.ends_with('\r') {
                self.buf.pop();
            }
        }
        Ok(Some(&self.buf))
    }
}

/// The cache file opened, its first line checked for the format and stepped over, with that line never held as a string
/// or a tree (a home folder's first line is megabytes of Node's own records). `None` for a file that is no format 4
/// cache.
fn open_after_head(file: &Path) -> Option<BufReader<File>> {
    let mut r = BufReader::new(File::open(file).ok()?);
    let head = head_members(&mut r, &["format"])?;
    if head
        .first()
        .and_then(|(k, v)| (k == "format").then_some(v))
        .and_then(Json::as_f64)
        != Some(FORMAT)
    {
        return None;
    }
    r.skip_until(b'\n').ok()?;
    Some(r)
}

/// Copies the first line of `from` (from its start) to `out`, without its line break, in the buffer's own pieces.
fn copy_head(from: &mut impl BufRead, out: &mut impl Write) -> Option<()> {
    loop {
        let buf = from.fill_buf().ok()?;
        if buf.is_empty() {
            return Some(());
        }
        if let Some(i) = buf.iter().position(|b| *b == b'\n') {
            let end = if i > 0 && buf[i - 1] == b'\r' {
                i - 1
            } else {
                i
            };
            return out.write_all(&buf[..end]).ok();
        }
        let n = buf.len();
        out.write_all(buf).ok()?;
        from.consume(n);
    }
}

/// How many verdicts `each_chunk` hands over at once.
pub const BATCH: usize = 100;

/// The verdicts of the cache file at `file`, `BATCH` (at most) at a time: `each` gets them as the line is read and they
/// are dropped when it returns, so no more than one line's text and one batch are in memory. Gives `None` for a file
/// that is no format 4 cache (`each` is never called then). A line that cannot be read ends the read: the verdicts of
/// the lines before it were handed over, and so were the whole verdicts of that line before the fault; the caller asks
/// about the rest again.
pub fn each_chunk(file: &Path, mut each: impl FnMut(Verdicts)) -> Option<()> {
    let mut lines = LineBuf::new(open_after_head(file)?);
    while let Ok(Some(l)) = lines.next_line() {
        let mut out = Verdicts::default();
        let whole = json::each_pair(l, &mut |dir, name, _, v| {
            if let Some(hit) = hit_of(&v) {
                out.put(&joined(dir, name), hit);
            }
            if out.len() >= BATCH {
                each(std::mem::take(&mut out));
            }
        });
        if whole.is_none() {
            return Some(());
        }
        if !out.is_empty() {
            each(out);
        }
    }
    Some(())
}

/// The cache file whole: the first line without `format` (kept as it was, so a write leaves `walkedAt`, `roots` and
/// the rest of what Node keeps there) and the verdicts.
#[derive(Debug, Default)]
pub struct Cache {
    pub head: Vec<(String, Json)>,
    pub verdicts: Verdicts,
}

impl Cache {
    /// The look keeps of the first line (`keeps`). An entry that is not whole is `None`, keeping its number's place.
    pub fn keeps(&self) -> Vec<Option<LookKeep>> {
        self.keeps_named(None)
    }

    /// How many look keeps the first line holds.
    pub fn keeps_len(&self) -> usize {
        match self.head.iter().find(|(k, _)| k == "keeps") {
            Some((_, Json::Arr(list))) => list.len(),
            _ => 0,
        }
    }

    /// As `keeps`, but only the entries whose number is in `named` are made: any other stays `None` in its place, so a
    /// cache that holds many keeps holds only the ones its verdicts name.
    pub fn keeps_named(&self, named: Option<&HashSet<u32>>) -> Vec<Option<LookKeep>> {
        let Some((_, Json::Arr(list))) = self.head.iter().find(|(k, _)| k == "keeps") else {
            return Vec::new();
        };
        list.iter()
            .enumerate()
            .map(|(n, k)| {
                if named.is_some_and(|w| !w.contains(&(n as u32))) {
                    return None;
                }
                Some(LookKeep {
                    look: k.get("look")?.as_str()?.to_string(),
                    rule: k.get("rule").and_then(Json::as_str).map(String::from),
                    verdict: k.get("verdict")?.render(),
                    low: k.get("low").and_then(Json::as_bool).unwrap_or(false),
                })
            })
            .collect()
    }
}

/// The numbers of the look keeps that the verdicts of `paths` name (a plain look keep or a held one), read a line at a
/// time with nothing kept but the numbers.
pub fn keeps_named_by(file: &Path, paths: &dyn Fn(&str) -> bool) -> HashSet<u32> {
    let mut out = HashSet::new();
    each_chunk(file, |chunk| {
        for (path, hit) in chunk.iter() {
            if !paths(path) {
                continue;
            }
            match hit {
                Hit::Look(n) => out.insert(*n),
                Hit::Held(h) => out.insert(h.number),
                Hit::Own(_) => false,
            };
        }
    });
    out
}

/// Reads the cache file at `file`; see `read_verdicts` for what is left out.
pub fn read_cache(file: &Path) -> Option<Cache> {
    read_cache_with(file, Some(None), None)
}

/// Only the first line: the look keeps and what Node keeps beside them, with no verdicts. A look needs no more, and
/// the verdict lines (the bulk of a large file) are never read.
pub fn read_head(file: &Path) -> Option<Cache> {
    read_cache_with(file, None, None)
}

/// The first line and the verdicts of the parent folders `dirs` (as `cache.mjs` writes them). A line that does not
/// name one of them is never parsed, and the others are read and dropped one at a time, so the file is never held
/// whole.
pub fn read_cache_for(file: &Path, dirs: &[String]) -> Option<Cache> {
    read_cache_with(file, Some(Some(dirs)), None)
}

/// The verdicts of the cache file at `file` for the paths in `found` only: a verdict of any other path is dropped as
/// its line is read, so a cache of 90,000 verdicts never sits in memory whole.
pub fn read_verdicts_of(file: &Path, found: &HashSet<String>) -> Option<Verdicts> {
    let mut dirs: Vec<String> = found.iter().map(|p| split(p).0.to_string()).collect();
    dirs.sort();
    dirs.dedup();
    read_cache_with(file, Some(Some(&dirs)), Some(found)).map(|c| c.verdicts)
}

/// `want`: `None` stops after the first line; `Some(None)` reads every verdict; `Some(Some(dirs))` only those of `dirs`.
/// `paths`, when given, keeps only the verdicts of those paths.
fn read_cache_with(
    file: &Path,
    want: Option<Option<&[String]>>,
    paths: Option<&HashSet<String>>,
) -> Option<Cache> {
    let mut reader = BufReader::new(File::open(file).ok()?);
    // The first line of a large cache holds Node's own records, megabytes of them, which this engine never reads.
    // A read that wants no verdicts takes only the members it uses, straight from the file, so that line is never
    // held as a string or a tree.
    let mut head = if want.is_none() {
        head_members(&mut reader, HEAD_WANTED)?
    } else {
        let mut first = String::new();
        reader.read_line(&mut first).ok()?;
        let Json::Obj(head) = parse(first.trim_end_matches(['\n', '\r']))? else {
            return None;
        };
        head
    };
    let lines = reader.lines();
    if head
        .first()
        .and_then(|(k, v)| (k == "format").then_some(v))
        .and_then(Json::as_f64)
        != Some(FORMAT)
    {
        return None;
    }
    head.remove(0);
    let mut out = Verdicts::default();
    let Some(want) = want else {
        return Some(Cache {
            head,
            verdicts: out,
        });
    };
    // A folder as it stands in a line: its key, quoted and escaped as Node writes it.
    let keys: Option<Vec<String>> = want.map(|d| {
        d.iter()
            .map(|d| format!("{}:", Json::Str(d.clone()).render()))
            .collect()
    });
    for line in lines {
        let line = line.ok()?;
        if keys
            .as_ref()
            .is_some_and(|k| !k.iter().any(|k| line.contains(k.as_str())))
        {
            continue;
        }
        let Json::Obj(parts) = parse(&line)? else {
            return None;
        };
        for (dir, names) in parts {
            if want.is_some_and(|d| !d.contains(&dir)) {
                continue;
            }
            let Json::Obj(names) = names else {
                return None;
            };
            for (name, v) in names {
                let path = joined(&dir, &name);
                if paths.is_some_and(|p| !p.contains(&path)) {
                    continue;
                }
                if let Some(hit) = hit_of(&v) {
                    out.put(&path, hit);
                }
            }
        }
    }
    Some(Cache {
        head,
        verdicts: out,
    })
}

/// The members of the first line the engine reads when it holds no verdicts: the format, the look keeps, the roots
/// the walk starts from and the git names it kept.
const HEAD_WANTED: &[&str] = &["format", "keeps", "roots", "git"];

fn peek(r: &mut impl BufRead) -> Option<u8> {
    r.fill_buf().ok()?.first().copied()
}

fn ws(r: &mut impl BufRead) {
    while matches!(peek(r), Some(b' ' | b'\t')) {
        r.consume(1);
    }
}

fn eat(r: &mut impl BufRead, want: u8) -> Option<()> {
    ws(r);
    (peek(r)? == want).then(|| r.consume(1))
}

/// One JSON value's bytes, copied into `keep` when given: a string, an object or array to its close, or a scalar.
fn value(r: &mut impl BufRead, mut keep: Option<&mut dyn Write>) -> Option<()> {
    ws(r);
    let (mut depth, mut quoted, mut escaped, mut first) = (0usize, false, false, true);
    loop {
        let c = peek(r)?;
        if !quoted && depth == 0 && !first && matches!(c, b',' | b'}' | b']' | b' ') {
            return Some(());
        }
        if c == b'\n' {
            return None;
        }
        r.consume(1);
        if let Some(k) = keep.as_deref_mut() {
            k.write_all(&[c]).ok()?;
        }
        if quoted {
            if escaped {
                escaped = false;
            } else if c == b'\\' {
                escaped = true;
            } else if c == b'"' {
                quoted = false;
                if depth == 0 {
                    return Some(());
                }
            }
        } else {
            match c {
                b'"' => quoted = true,
                b'{' | b'[' => depth += 1,
                b'}' | b']' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(());
                    }
                }
                _ => {}
            }
        }
        first = false;
    }
}

/// The members `wanted` of the one-line object at the start of `from`, in file order, read a byte at a time: every
/// other member is stepped over and never stored, so memory is the size of the members kept. `None` when the line is
/// not one whole object.
fn head_members(from: &mut impl BufRead, wanted: &[&str]) -> Option<Vec<(String, Json)>> {
    eat(from, b'{')?;
    let mut out = Vec::new();
    ws(from);
    if peek(from)? == b'}' {
        from.consume(1);
        return Some(out);
    }
    loop {
        ws(from);
        let mut key = Vec::new();
        if peek(from)? != b'"' {
            return None;
        }
        value(from, Some(&mut key))?;
        let Json::Str(key) = parse(std::str::from_utf8(&key).ok()?)? else {
            return None;
        };
        eat(from, b':')?;
        if wanted.contains(&key.as_str()) {
            let mut text = Vec::new();
            value(from, Some(&mut text))?;
            out.push((key, parse(std::str::from_utf8(&text).ok()?)?));
        } else {
            value(from, None)?;
        }
        ws(from);
        match peek(from)? {
            b',' => from.consume(1),
            b'}' => {
                from.consume(1);
                return Some(out);
            }
            _ => return None,
        }
    }
}

/// Copies the one-line object at the start of `from` to `out` with its `keeps` member replaced by `keeps`, member by
/// member, so the megabytes of Node's records on that line are never held.
fn splice_keeps(from: &mut impl BufRead, out: &mut dyn Write, keeps: &str) -> Option<()> {
    eat(from, b'{')?;
    out.write_all(b"{").ok()?;
    loop {
        ws(from);
        match peek(from)? {
            b'}' => break,
            b',' => {
                from.consume(1);
                continue;
            }
            b'"' => {}
            _ => return None,
        }
        let mut key = Vec::new();
        value(from, Some(&mut key))?;
        eat(from, b':')?;
        if key == b"\"keeps\"" {
            value(from, None)?;
            continue;
        }
        out.write_all(&key).ok()?;
        out.write_all(b":").ok()?;
        value(from, Some(&mut *out))?;
        out.write_all(b",").ok()?;
    }
    write!(out, "\"keeps\":{keeps}}}").ok()
}

/// The write of the engine that owns the file, made from the file itself a line at a time, so the verdicts are never
/// held whole: each verdict `pick` accepts (it may change it) and then each of `added`. The first line is carried over,
/// with its `keeps` replaced by `keeps` when given. A file that is missing or no format 4 cache starts a new one.
pub fn write_owned(
    file: &Path,
    keeps: Option<&Json>,
    pick: &mut dyn FnMut(&str, &mut Hit) -> bool,
    added: &mut Spool,
    remap: &mut dyn FnMut(&mut Hit),
) -> std::io::Result<()> {
    let old = open_after_head(file);
    crate::replace::replace(file, |out| {
        let failed = || std::io::Error::other("cache not written");
        let mut line = Line::default();
        match old {
            Some(mut from) => {
                from.rewind()?;
                match keeps {
                    Some(k) => splice_keeps(&mut from, out, &k.render()).ok_or_else(failed)?,
                    None => copy_head(&mut from, out).ok_or_else(failed)?,
                }
                from.skip_until(b'\n')?;
                let mut lines = LineBuf::new(from);
                while let Some(text) = lines.next_line()? {
                    let mut ok = true;
                    let whole = json::each_pair(text, &mut |dir, name, _, v| {
                        let Some(mut hit) = hit_of(&v) else {
                            return;
                        };
                        if ok && pick(&joined(dir, name), &mut hit) {
                            ok = line.put(out, dir, name, &json_of(&hit).render()).is_some();
                        }
                    });
                    if !ok {
                        return Err(failed());
                    }
                    if whole.is_none() {
                        break;
                    }
                }
            }
            None => {
                let mut first = vec![("format".to_string(), Json::Num(FORMAT))];
                first.extend(keeps.map(|k| ("keeps".to_string(), k.clone())));
                out.write_all(Json::Obj(first).render().as_bytes())?;
            }
        }
        let mut bad = false;
        added.each_judged(&mut |path, hit| {
            if bad {
                return;
            }
            remap(hit);
            let (dir, name) = split(path);
            bad = line.put(out, dir, name, &json_of(hit).render()).is_none();
        });
        if bad {
            return Err(failed());
        }
        line.flush(out).ok_or_else(failed)
    })
}

/// How many verdicts one line holds, as in `src/cache.mjs`.
pub const CHUNK: usize = 1000;

/// A verdict as Node reads it back.
fn json_of(hit: &Hit) -> Json {
    match hit {
        Hit::Look(n) => Json::Num(*n as f64),
        Hit::Held(h) => {
            let mut a = vec![Json::Num(h.number as f64), Json::Num(h.until as f64)];
            if let Some(hold) = h.hold {
                a.push(Json::Num(hold as f64));
            }
            Json::Arr(a)
        }
        Hit::Own(o) => {
            let mut f = vec![("keep".to_string(), Json::Str(o.keep.clone()))];
            if o.question != 0 {
                f.push(("question".to_string(), Json::Num(o.question as f64)));
            }
            f.push(("print".to_string(), Json::Str(o.print.clone())));
            f.push(("until".to_string(), Json::Num(o.until as f64)));
            for (k, text) in &o.extra {
                if let Some(v) = parse(text) {
                    f.push((k.clone(), v));
                }
            }
            Json::Obj(f)
        }
    }
}

/// A path split at its last `/` into parent and name; a path with none has the parent `"\0"`, as Node does.
fn split(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(i) => (&path[..i], &path[i + 1..]),
        None => ("\0", path),
    }
}

/// Rewrites the cache file `from` into `to` a line at a time, keeping only the verdicts whose path `keep` accepts.
/// The first line is kept as it was, and each verdict is carried over as it was read, so a field this port does not
/// know stays. At most one input line and one output chunk are in memory, whatever the file holds. `to` is made
/// through a temporary file and a rename, and may be `from`. Gives the number of verdicts kept, or `None` for a
/// file that is no format 4 cache (nothing is written then).
pub fn rewrite_cache(
    from: &Path,
    to: &Path,
    keep: &mut dyn FnMut(&str) -> bool,
) -> std::io::Result<Option<usize>> {
    let Ok(file) = File::open(from) else {
        return Ok(None);
    };
    let mut lines = BufReader::new(file).lines();
    let Some(first) = lines.next().transpose()? else {
        return Ok(None);
    };
    let is_format = matches!(parse(&first), Some(Json::Obj(h))
        if h.first().is_some_and(|(k, v)| k == "format" && v.as_f64() == Some(FORMAT)));
    if !is_format {
        return Ok(None);
    }
    crate::replace::replace(to, |out| {
        out.write_all(first.as_bytes())?;
        let (mut kept, mut n) = (0, 0);
        let mut part: Vec<(String, Json)> = Vec::new();
        for line in lines {
            let Some(Json::Obj(dirs)) = parse(&line?) else {
                return Err(std::io::Error::other(
                    "a line of the cache is not an object",
                ));
            };
            for (dir, names) in dirs {
                let Json::Obj(names) = names else {
                    return Err(std::io::Error::other(
                        "a folder of the cache is not an object",
                    ));
                };
                let mut mine: Vec<(String, Json)> = Vec::new();
                for (name, v) in names {
                    if keep(&joined(&dir, &name)) {
                        mine.push((name, v));
                        kept += 1;
                        n += 1;
                        if n == CHUNK {
                            part.push((dir.clone(), Json::Obj(std::mem::take(&mut mine))));
                            let text = Json::Obj(std::mem::take(&mut part)).render();
                            write!(out, "\n{text}")?;
                            n = 0;
                        }
                    }
                }
                if !mine.is_empty() {
                    part.push((dir, Json::Obj(mine)));
                }
            }
        }
        if !part.is_empty() {
            write!(out, "\n{}", Json::Obj(part).render())?;
        }
        Ok(Some(kept))
    })
}

/// Writes the cache the way Node does: the first line (`format` first, then `head`), then one line for each
/// `CHUNK` verdicts, into a temporary file beside `file` and then a rename. A failed write leaves the old file.
pub fn write_cache(file: &Path, cache: &Cache) -> std::io::Result<()> {
    let mut first = vec![("format".to_string(), Json::Num(FORMAT))];
    first.extend(cache.head.iter().filter(|(k, _)| k != "format").cloned());
    let mut by_dir: BTreeMap<&str, BTreeMap<&str, Json>> = BTreeMap::new();
    for (path, hit) in cache.verdicts.iter() {
        let (dir, name) = split(path);
        by_dir.entry(dir).or_default().insert(name, json_of(hit));
    }
    crate::replace::replace(file, |f| {
        f.write_all(Json::Obj(first).render().as_bytes())?;
        let mut part: Vec<(String, Json)> = Vec::new();
        let mut n = 0;
        for (dir, names) in by_dir {
            let mut mine: Vec<(String, Json)> = Vec::new();
            for (name, v) in names {
                mine.push((name.to_string(), v));
                n += 1;
                if n == CHUNK {
                    part.push((dir.to_string(), Json::Obj(std::mem::take(&mut mine))));
                    let line = Json::Obj(std::mem::take(&mut part)).render();
                    f.write_all(format!("\n{line}").as_bytes())?;
                    n = 0;
                }
            }
            if !mine.is_empty() {
                part.push((dir.to_string(), Json::Obj(mine)));
            }
        }
        if !part.is_empty() {
            f.write_all(format!("\n{}", Json::Obj(part).render()).as_bytes())?;
        }
        Ok(())
    })
}

/// What `rewrite_keeping` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rewrite {
    pub kept: usize,
    pub dropped: usize,
}

/// Rewrites the cache file at `file` a line at a time, keeping only the verdicts of the paths in `found` (the
/// repositories the loop found). The head line is copied as it is; kept verdicts are written `CHUNK` to a line into a
/// temporary file beside it, which then replaces the file. Only one line of the file is in memory at a time. A
/// missing, cut or other-format file is left as it is and gives `None`.
pub fn rewrite_keeping(file: &Path, found: &HashSet<String>) -> Option<Rewrite> {
    rewrite_keeping_by(file, |p| found.contains(p))
}

/// As `rewrite_keeping`, with the keep decided by `keep` for each path, so a caller need not hold the paths themselves
/// (the loop holds one 64-bit hash for each repository it found).
pub fn rewrite_keeping_by(file: &Path, keep: impl Fn(&str) -> bool) -> Option<Rewrite> {
    rewrite_keeping_with(file, keep, &Verdicts::default())
}

/// `rewrite_keeping_by`, and the verdicts in `added` are written too: one that the file already holds is replaced, and
/// the others are written after the kept ones, `CHUNK` to a line. The file is still read a line at a time.
pub fn rewrite_keeping_with(
    file: &Path,
    keep: impl Fn(&str) -> bool,
    added: &dyn Added,
) -> Option<Rewrite> {
    let mut from = open_after_head(file)?;
    // The first line is copied as it is, from the start of the same open file, and never held whole.
    from.rewind().ok()?;
    crate::replace::replace_private(file, |out| {
        write_kept(out, from, &keep, added).ok_or_else(|| std::io::Error::other("cache not kept"))
    })
    .ok()
}

fn write_kept(
    mut out: &mut BufWriter<File>,
    mut from: BufReader<File>,
    keep: &dyn Fn(&str) -> bool,
    added: &dyn Added,
) -> Option<Rewrite> {
    copy_head(&mut from, &mut out)?;
    from.skip_until(b'\n').ok()?;
    let mut lines = LineBuf::new(from);
    let mut line = Line::default();
    let (mut kept, mut dropped) = (0usize, 0usize);
    while let Some(text) = lines.next_line().ok()? {
        // Each verdict is read, tested and written on its own, so no tree of the line and no list of the output
        // chunk is built: one line of text, one output chunk of text and one verdict are in memory.
        let mut failed = false;
        json::each_pair(text, &mut |dir, name, _, v| {
            if failed {
                return;
            }
            let whole = joined(dir, name);
            if added.contains(&whole) {
                // Replaced by the verdict this walk judged.
                return;
            }
            if !keep(&whole) {
                dropped += 1;
                return;
            }
            kept += 1;
            failed = line.put(&mut out, dir, name, &v.render()).is_none();
        })?;
        if failed {
            return None;
        }
    }
    kept += added.write_all(out, &mut line)?;
    line.flush(&mut out)?;
    out.flush().ok()?;
    Some(Rewrite { kept, dropped })
}

/// The verdicts a rewrite adds to the file: each replaces the file's own verdict of its path.
pub trait Added {
    /// Whether the file's verdict of `path` is replaced (an answer of yes that is wrong only costs that verdict, which
    /// is judged again at the next walk).
    fn contains(&self, path: &str) -> bool;
    /// Writes the added verdicts after the ones kept; gives how many.
    fn write_all(&self, out: &mut BufWriter<File>, line: &mut Line) -> Option<usize>;
}

impl Added for Verdicts {
    fn contains(&self, path: &str) -> bool {
        Verdicts::contains(self, path)
    }
    fn write_all(&self, out: &mut BufWriter<File>, line: &mut Line) -> Option<usize> {
        let mut n = 0;
        for (path, hit) in self.iter() {
            let (dir, name) = split(path);
            line.put(out, dir, name, &json_of(hit).render())?;
            n += 1;
        }
        Some(n)
    }
}

/// Bits of the filter that tells which paths the spool holds (256 KB).
const SPOOL_BITS: usize = 1 << 21;
/// The verdicts held before they go to the spool file.
const SPOOL_AT: usize = 256;

/// The verdicts a walk judged, held a few hundred at a time and written to a file beside the cache as they come, so the
/// memory of a walk does not grow with the folders it judged. The rewrite copies the file after the kept verdicts, and
/// asks a small filter (`contains`) which of the file's own verdicts the spool replaces.
pub struct Spool {
    buf: Verdicts,
    /// The cache file the spool lies beside.
    near: std::path::PathBuf,
    /// The spool's draft file: removed when the spool is dropped.
    draft: Option<crate::replace::Draft>,
    out: Option<BufWriter<File>>,
    /// The file once written and closed, to be copied.
    done: Option<File>,
    line: Line,
    bits: Vec<u8>,
    written: usize,
    /// The look keep numbers the written verdicts name.
    numbers: BTreeSet<u32>,
}

impl Default for Spool {
    fn default() -> Spool {
        Spool::none()
    }
}

impl Spool {
    /// A spool that holds nothing and is never written (no cache file is given).
    pub fn none() -> Spool {
        Spool::beside(Path::new(""))
    }

    /// A spool whose file lies beside `cache`.
    pub fn beside(cache: &Path) -> Spool {
        Spool {
            buf: Verdicts::default(),
            near: cache.to_path_buf(),
            draft: None,
            out: None,
            done: None,
            line: Line::default(),
            bits: Vec::new(),
            written: 0,
            numbers: BTreeSet::new(),
        }
    }

    /// The verdicts held, for `record_judged`.
    pub fn verdicts(&mut self) -> &mut Verdicts {
        &mut self.buf
    }

    fn marks(path: &str) -> [usize; 4] {
        let h = crate::owners::fnv1a(path);
        let (a, b) = (h as u32 as usize, (h >> 32) as u32 as usize | 1);
        [0, 1, 2, 3].map(|i: usize| a.wrapping_add(b.wrapping_mul(i)) % SPOOL_BITS)
    }

    /// Writes the verdicts held to the file once they are many.
    pub fn settle(&mut self) {
        if self.buf.len() >= SPOOL_AT {
            self.spill();
        }
    }

    fn spill(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        if self.bits.is_empty() {
            self.bits = vec![0; SPOOL_BITS / 8];
        }
        if self.out.is_none() {
            // A spool is a draft beside the cache that is never renamed: it is removed when the walk ends.
            if let Ok((draft, file)) = crate::replace::Draft::open(
                &self.near,
                &format!("spool-{}", std::process::id()),
                Some(0o600),
            ) {
                self.draft = Some(draft);
                self.out = Some(BufWriter::new(file));
            }
        }
        let mut buf = std::mem::take(&mut self.buf);
        for (path, hit) in buf.iter_mut() {
            self.numbers.extend(hit.number_mut().map(|n| *n));
            for m in Spool::marks(path) {
                self.bits[m / 8] |= 1 << (m % 8);
            }
            if let Some(out) = self.out.as_mut() {
                let (dir, name) = split(path);
                if self
                    .line
                    .put(out, dir, name, &json_of(hit).render())
                    .is_some()
                {
                    self.written += 1;
                }
            }
        }
        if let Some(out) = self.out.as_mut() {
            let _ = self.line.flush(out);
        }
    }

    /// Writes what is held and closes the file: the rewrite reads it whole.
    pub fn close(&mut self) {
        self.spill();
        if let Some(mut out) = self.out.take() {
            let _ = out.flush();
            self.done = out.into_inner().ok();
        }
    }

    /// The look keep numbers the verdicts named, held or written.
    pub fn numbers(&mut self) -> BTreeSet<u32> {
        let mut all = self.numbers.clone();
        for (_, hit) in self.buf.iter_mut() {
            all.extend(hit.number_mut().map(|n| *n));
        }
        all
    }

    /// Gives each verdict the spool holds, the ones written and closed first, a line at a time, so they are never held
    /// whole. The ones still held are given in path order.
    pub fn each_judged(&mut self, each: &mut dyn FnMut(&str, &mut Hit)) {
        if let Some(from) = self.done.as_mut() {
            if from.rewind().is_ok() {
                let mut lines = LineBuf::new(BufReader::new(&*from));
                while let Ok(Some(text)) = lines.next_line() {
                    // The spool's lines each begin after a line break: the first one is empty.
                    if text.is_empty() {
                        continue;
                    }
                    let whole = json::each_pair(text, &mut |dir, name, _, v| {
                        if let Some(mut hit) = hit_of(&v) {
                            each(&joined(dir, name), &mut hit);
                        }
                    });
                    if whole.is_none() {
                        break;
                    }
                }
            }
        }
        let mut held: Vec<(&String, &mut Hit)> = self.buf.iter_mut().collect();
        held.sort_by(|a, b| split(a.0).cmp(&split(b.0)));
        for (path, hit) in held {
            each(path, hit);
        }
    }

    /// The number of verdicts judged and recorded.
    pub fn len(&self) -> usize {
        self.buf.len() + self.written
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Added for Spool {
    fn contains(&self, path: &str) -> bool {
        self.buf.contains(path)
            || (!self.bits.is_empty()
                && Spool::marks(path)
                    .iter()
                    .all(|m| self.bits[m / 8] & (1 << (m % 8)) != 0))
    }

    fn write_all(&self, out: &mut BufWriter<File>, line: &mut Line) -> Option<usize> {
        let mut n = 0;
        for (path, hit) in self.buf.iter() {
            let (dir, name) = split(path);
            line.put(out, dir, name, &json_of(hit).render())?;
            n += 1;
        }
        line.flush(out)?;
        if self.written > 0 {
            use std::io::Seek;
            let mut from = self.done.as_ref()?;
            from.rewind().ok()?;
            std::io::copy(&mut from, out).ok()?;
            n += self.written;
        }
        Some(n)
    }
}

/// One output line of the cache as text: up to `CHUNK` verdicts, `{"dir":{"name":verdict,...},...}`, a folder that
/// follows its own kept as one object.
#[derive(Default)]
pub struct Line {
    text: String,
    dir: Option<String>,
    /// The folders already in the line.
    dirs: HashSet<String>,
    n: usize,
}

impl Line {
    fn add(&mut self, dir: &str, name: &str, verdict: &str) {
        if self.dir.as_deref() == Some(dir) {
            self.text.push(',');
        } else {
            self.text
                .push_str(if self.dir.is_some() { "}," } else { "{" });
            Json::Str(dir.to_string()).write(&mut self.text);
            self.text.push_str(":{");
            self.dir = Some(dir.to_string());
            self.dirs.insert(dir.to_string());
        }
        Json::Str(name.to_string()).write(&mut self.text);
        self.text.push(':');
        self.text.push_str(verdict);
        self.n += 1;
    }

    /// Adds one verdict, first starting a new line when this one is full or already holds `dir` further back (a
    /// repeated key in one object is read as its last value only).
    fn put(&mut self, out: &mut impl Write, dir: &str, name: &str, verdict: &str) -> Option<()> {
        if self.full() || (self.dir.as_deref() != Some(dir) && self.dirs.contains(dir)) {
            self.flush(out)?;
        }
        self.add(dir, name, verdict);
        Some(())
    }

    fn full(&self) -> bool {
        self.n >= CHUNK
    }

    /// Writes the line (after a line break) and starts the next; `None` when the write failed.
    fn flush(&mut self, out: &mut impl Write) -> Option<()> {
        if self.n > 0 {
            self.text.push_str("}}");
            out.write_all(b"\n").ok()?;
            out.write_all(self.text.as_bytes()).ok()?;
        }
        self.text.clear();
        self.dir = None;
        self.dirs.clear();
        self.n = 0;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_spool_writes_the_judged_verdicts_to_a_file_and_the_rewrite_replaces_the_old_ones_and_leaves_no_file(
    ) {
        let dir = std::env::temp_dir().join(format!("sj-rs-spool-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("cache.json");
        fs::write(
            &file,
            "{\"format\":4}\n{\"/a\":{\"old\":7,\"stay\":8,\"gone\":9}}\n",
        )
        .unwrap();
        let mut spool = Spool::beside(&file);
        let own = |why: &str| {
            Hit::Own(OwnKeep {
                keep: why.to_string(),
                question: 0,
                print: "p".to_string(),
                until: 5,
                extra: Vec::new(),
            })
        };
        // More than the spool holds at once, so some go to its file and some stay held.
        for n in 0..(SPOOL_AT + 10) {
            spool.verdicts().put(&format!("/a/new{n}"), own("in use"));
            spool.settle();
        }
        spool.verdicts().put("/a/old", own("fresh"));
        spool.settle();
        spool.close();
        assert_eq!(spool.len(), SPOOL_AT + 11);
        let r = rewrite_keeping_with(&file, |p| p != "/a/gone", &spool).unwrap();
        assert_eq!(r.kept, 1 + SPOOL_AT + 11);
        assert_eq!(r.dropped, 1);
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("\"stay\":8"), "{text}");
        assert!(
            !text.contains("\"old\":7") && !text.contains("\"gone\""),
            "{text}"
        );
        assert!(text.contains("\"old\":{\"keep\":\"fresh\""), "{text}");
        assert_eq!(text.matches("\"keep\":\"in use\"").count(), SPOOL_AT + 10);
        drop(spool);
        let mut left: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["cache.json"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cache_with_many_look_keeps_makes_only_the_keeps_its_verdicts_name() {
        let dir = std::env::temp_dir().join(format!("sj-rs-named-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("cache.json");
        let keeps: Vec<String> = (0..400)
            .map(|i| format!(r#"{{"look":"print-{i}","rule":null,"verdict":{{"keep":"in use"}}}}"#))
            .collect();
        let text = format!(
            "{{\"format\":4,\"keeps\":[{}]}}\n{{\"/a\":{{\"one\":7,\"two\":[300,99,5],\"three\":9}}}}\n",
            keeps.join(",")
        );
        fs::write(&file, text).unwrap();
        let head = read_head(&file).unwrap();
        assert_eq!(head.keeps_len(), 400);
        let named = keeps_named_by(&file, &|p| p != "/a/three");
        assert_eq!(named.len(), 2);
        let made = head.keeps_named(Some(&named));
        assert_eq!(made.len(), 400);
        assert_eq!(made.iter().filter(|k| k.is_some()).count(), 2);
        assert_eq!(made[7].as_ref().unwrap().look, "print-7");
        assert_eq!(made[300].as_ref().unwrap().look, "print-300");
        assert!(made[9].is_none());
        assert_eq!(head.keeps().iter().filter(|k| k.is_some()).count(), 400);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_head_read_keeps_only_the_members_it_uses_and_steps_over_the_rest() {
        let text = "{\"format\":4,\"records\":{\"/a\":{\"k\":\"}\\\"{\",\"l\":[1,{\"m\":null}]}},\"keeps\":[1,2],\"seen\":true,\"n\":12.5,\"roots\":[\"/r\"],\"git\":{\"/r\":{\"used\":5}}}\n{\"/a\":{}}";
        let mut from = std::io::Cursor::new(text);
        let head = head_members(&mut from, HEAD_WANTED).unwrap();
        let keys: Vec<&str> = head.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["format", "keeps", "roots", "git"]);
        assert_eq!(head[0].1.as_f64(), Some(4.0));
        assert_eq!(head[1].1.render(), "[1,2]");
        assert_eq!(head[2].1.render(), "[\"/r\"]");
        assert_eq!(head[3].1.get("/r").unwrap().render(), "{\"used\":5}");
        assert!(head_members(&mut std::io::Cursor::new("{\"a\":[1,2\n}"), HEAD_WANTED).is_none());
    }

    #[test]
    fn one_buffer_holds_each_line_in_turn_and_takes_the_line_break_off() {
        let text = "{\"format\":4}\r\n{\"a\":{}}\nlast";
        let mut lines = LineBuf::new(std::io::Cursor::new(text));
        assert_eq!(lines.next_line().unwrap(), Some("{\"format\":4}"));
        let (ptr, cap) = (lines.buf.as_ptr(), lines.buf.capacity());
        assert_eq!(lines.next_line().unwrap(), Some("{\"a\":{}}"));
        assert_eq!(lines.next_line().unwrap(), Some("last"));
        assert_eq!(lines.next_line().unwrap(), None);
        assert_eq!((lines.buf.as_ptr(), lines.buf.capacity()), (ptr, cap));
    }

    #[test]
    fn an_owned_write_carries_the_picked_verdicts_and_the_first_line_but_for_its_keeps() {
        let dir = std::env::temp_dir().join(format!("sj-rs-owned-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("cache.json");
        // The folder /a comes back on a later line, after another one.
        let text = "{\"format\":4,\"keeps\":[{\"look\":\"old\"}],\"records\":{\"k\":\"}\\\"{\"},\"walkedAt\":7}\n{\"/a\":{\"one\":0,\"gone\":0},\"/b\":{\"two\":[1,9]}}\n{\"/a\":{\"three\":3}}\n";
        fs::write(&file, text).unwrap();
        let mut added = Spool::none();
        added.verdicts().put("/b/new", Hit::Look(5));
        added.verdicts().put("/a/new", Hit::Look(4));
        let keeps = Json::Arr(vec![Json::Num(1.0)]);
        write_owned(
            &file,
            Some(&keeps),
            &mut |p, _| p != "/a/gone",
            &mut added,
            &mut |_| {},
        )
        .unwrap();
        let out = fs::read_to_string(&file).unwrap();
        let mut lines = out.lines();
        assert_eq!(
            lines.next().unwrap(),
            "{\"format\":4,\"records\":{\"k\":\"}\\\"{\"},\"walkedAt\":7,\"keeps\":[1]}"
        );
        // No object names a folder twice: Node would read only the last.
        for line in lines {
            let Some(Json::Obj(dirs)) = parse(line) else {
                panic!("{out}");
            };
            let mut names: Vec<&String> = dirs.iter().map(|d| &d.0).collect();
            names.sort();
            names.dedup();
            assert_eq!(names.len(), dirs.len(), "{line}");
        }
        let v = read_verdicts(&file).unwrap();
        assert_eq!(v.len(), 5, "{out}");
        assert!(!v.contains("/a/gone"));
        assert!(v.contains("/a/one") && v.contains("/a/three") && v.contains("/a/new"));
        // With no file, a new one holds what was judged.
        let fresh = dir.join("new.json");
        write_owned(&fresh, None, &mut |_, _| false, &mut added, &mut |_| {}).unwrap();
        assert_eq!(read_verdicts(&fresh).unwrap().len(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_spool_gives_back_every_verdict_it_wrote_and_the_ones_it_held_and_the_numbers_they_name() {
        let dir = std::env::temp_dir().join(format!("sj-rs-spool-each-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut spool = Spool::beside(&dir.join("cache.json"));
        for i in 0..(SPOOL_AT * 2 + 5) {
            spool
                .verdicts()
                .put(&format!("/r/d{}/n{i}", i % 7), Hit::Look(i as u32 % 3));
            spool.settle();
        }
        assert_eq!(spool.len(), SPOOL_AT * 2 + 5);
        assert_eq!(spool.numbers(), BTreeSet::from([0, 1, 2]));
        spool.close();
        let mut seen = HashSet::new();
        spool.each_judged(&mut |p, h| {
            assert!(matches!(h, Hit::Look(_)));
            seen.insert(p.to_string());
        });
        assert_eq!(seen.len(), SPOOL_AT * 2 + 5);
        drop(spool);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_output_line_is_the_compact_text_of_its_folders() {
        let mut line = Line::default();
        line.add("/r", "a", "1");
        line.add("/r", "b", "[2,3]");
        line.add("/s", "c\"", "{\"k\":\"v\"}");
        assert!(!line.full());
        let mut out = Vec::new();
        line.flush(&mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "\n{\"/r\":{\"a\":1,\"b\":[2,3]},\"/s\":{\"c\\\"\":{\"k\":\"v\"}}}"
        );
        let mut again = Vec::new();
        line.flush(&mut again).unwrap();
        assert!(again.is_empty());
    }
}
