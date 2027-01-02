//! The reader for the Claude desktop app: its session records and its worktree registry, from every app folder
//! (`Claude` and each `Claude-*`). Port of `src/owners/desktop.mjs`.
//!
//!   no        an unarchived record names the item (a session with no process is paused, not over), or only the
//!             app's registry names it
//!   yes       the item is exactly what an archived record names, and no unarchived one names it (an archived side
//!             chat names nothing: it is archived while it runs, in its parent's folder)
//!   not mine  nothing names it, or a record that named it has vanished
//!
//! A record that vanished is never taken for archived. If several vanish between two looks, the reader refuses to
//! answer for that run. Each record is cut to its paths, ids and archived flag as it is read, kept in the cache and
//! read again only when its time or size changes. A record or registry that cannot be read is an error.

use super::transcripts::Transcripts;
use super::{path_keys, under, Answer, Item, OwnerError};
use crate::json::{parse, Json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::rc::Rc;

/// One session record, cut to what the reader needs. Its names are kept as 63-bit hashes, never as text: a home folder
/// holds well over a thousand records, and a record names the same long paths again and again. A hash that met another
/// is as unlikely as 1 in 10^11, and the tables check the live set first.
#[derive(Debug, Clone, Default)]
pub struct Record {
    /// The hashes the record names, in one allocation: the path keys (itself and its resolved one), then the folders
    /// above those keys (kept only for a record that is not archived), then the session ids.
    data: Box<[u64]>,
    /// How many of `data` are path keys, and how many are folders above them.
    n_keys: u32,
    n_above: u32,
    /// A hash of what the short numbers are asked with (the CLI session and the working folders), the archived flag
    /// and the side flag. The text itself is read again from the records when a short number is asked, which is rare.
    part: u64,
    archived: bool,
    side: bool,
}

impl Record {
    fn new(
        keys: &[u64],
        above: &[u64],
        ids: &[u64],
        part: u64,
        archived: bool,
        side: bool,
    ) -> Record {
        Record {
            data: keys.iter().chain(above).chain(ids).copied().collect(),
            n_keys: keys.len() as u32,
            n_above: above.len() as u32,
            part,
            archived,
            side,
        }
    }
    fn keys(&self) -> &[u64] {
        &self.data[..self.n_keys as usize]
    }
    fn above(&self) -> &[u64] {
        &self.data[self.n_keys as usize..(self.n_keys + self.n_above) as usize]
    }
    fn ids(&self) -> &[u64] {
        &self.data[(self.n_keys + self.n_above) as usize..]
    }
}

/// A record as the cache keeps it: by the hash of its file's path, with the hash of the text that says whether its file
/// changed and the hash of the folder it was found under. No path is held: a home folder holds well over a thousand.
#[derive(Debug, Clone)]
struct Stored {
    key: u64,
    /// The folder it was found under, as the look listed it.
    dir: u64,
    /// The folder that holds the file.
    parent: u64,
    record: Record,
}

/// The hash of a file's path or a folder's name, as the cache keys its records.
fn path_id(p: &str) -> u64 {
    super::fnv1a(p)
}

/// A name as a hash with its lowest bit clear (the tables use that bit).
fn hashed(s: &str) -> u64 {
    super::fnv1a(s) & !1
}

/// A set of names that each say whether an unarchived record names them: sorted hashes whose lowest bit is that flag.
#[derive(Default)]
struct Flags(Vec<u64>);

impl Flags {
    fn from(mut all: Vec<u64>) -> Flags {
        all.sort_unstable();
        // The same name more than once: it is open when any of its entries is.
        let mut out: Vec<u64> = Vec::with_capacity(all.len());
        for e in all {
            match out.last_mut() {
                Some(last) if *last & !1 == e & !1 => *last |= e & 1,
                _ => out.push(e),
            }
        }
        out.shrink_to_fit();
        Flags(out)
    }

    fn get(&self, name: &str) -> Option<bool> {
        let h = hashed(name);
        let i = self.0.partition_point(|e| *e < h);
        self.0.get(i).filter(|e| **e & !1 == h).map(|e| e & 1 == 1)
    }
}

/// A set of names as sorted hashes.
#[derive(Default)]
struct Hashes(Vec<u64>);

impl Hashes {
    fn from(mut all: Vec<u64>) -> Hashes {
        all.sort_unstable();
        all.dedup();
        all.shrink_to_fit();
        Hashes(all)
    }

    fn has(&self, name: &str) -> bool {
        self.0.binary_search(&hashed(name)).is_ok()
    }
}

/// What a look builds from the records, kept while no record changes: the tables that answer a question, and what the
/// short numbers are asked with.
#[derive(Default)]
struct Built {
    by_id: Flags,
    by_path: Flags,
    above: Hashes,
    /// Keys the derived short-number table to these records. Made once with the tables, so a repeat look hashes no record.
    sig: u64,
}

/// File event mode: the stream names each record written, made or removed in the folders it watches, so a look in step
/// with the stream does no `readdir`, no `stat` and no rebuild of its tables.
#[derive(Default)]
struct Events {
    /// The folders (as the stream names paths) the stream watches.
    watched: Vec<String>,
    /// The record folders of the last full look, as given, and as the stream names them.
    dirs: Vec<(String, String)>,
    /// True once a full look ran with every folder watched and no event has been lost since.
    synced: bool,
    /// Records the stream named since the last look, as given.
    dirty: HashSet<String>,
}

/// What the reader keeps between looks.
#[derive(Default)]
pub struct DesktopCache {
    records: HashMap<u64, Stored>,
    pub vanished: bool,
    events: Option<Events>,
    built: Option<Rc<Built>>,
    /// The looks that found every record by the stream, with no `readdir` and no `stat`, in all.
    pub looks_trusted: u64,
}

impl DesktopCache {
    /// Feeds this cache from the file event stream that watches `watched` (paths as the stream names them). A look
    /// reads the records again only when the stream names one, and one full look runs first.
    pub fn attach_events(&mut self, watched: Vec<String>) {
        self.events = Some(Events {
            watched,
            ..Events::default()
        });
        self.built = None;
    }

    /// The stream named these record files as written, made, removed or renamed since the last call.
    pub fn note_dirty_files(&mut self, files: &[String]) {
        let Some(ev) = self.events.as_mut() else {
            return;
        };
        for f in files {
            for (given, real) in &ev.dirs {
                if let Some(rest) = f.strip_prefix(real.as_str()) {
                    if rest.starts_with('/') {
                        ev.dirty.insert(format!("{given}{rest}"));
                        break;
                    }
                }
            }
        }
    }

    /// Lets go of every record and table, for the time between two walks: the next look reads the record folders
    /// again in full (the stream stays attached, and is in step again after that look).
    pub fn release(&mut self) {
        self.records = HashMap::new();
        self.built = None;
        if let Some(ev) = self.events.as_mut() {
            ev.synced = false;
            ev.dirty.clear();
        }
    }

    /// The stream lost events: the next look reads every record folder again.
    pub fn events_lost(&mut self) {
        if let Some(ev) = self.events.as_mut() {
            ev.synced = false;
            ev.dirty.clear();
        }
        self.built = None;
    }
}

fn is_app_folder(n: &str) -> bool {
    n == "Claude" || n.strip_prefix("Claude-").is_some_and(|r| !r.is_empty())
}

/// `path`, and the same file in each sibling app folder when it sits in the one named `Claude`.
pub fn app_folder_copies(path: &str) -> Vec<String> {
    let parts: Vec<&str> = path.split('/').collect();
    let Some(at) = parts.iter().rposition(|p| *p == "Claude") else {
        return vec![path.to_string()];
    };
    if at < 1 || at >= parts.len() - 1 {
        return vec![path.to_string()];
    }
    let base = parts[..at].join("/");
    let rest = parts[at + 1..].join("/");
    let Ok(ents) = fs::read_dir(&base) else {
        return vec![path.to_string()];
    };
    let mut names: Vec<String> = ents
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| is_app_folder(n))
        .collect();
    names.sort();
    let mut out = vec![path.to_string()];
    for n in names {
        let copy = format!("{base}/{n}/{rest}");
        if !out.contains(&copy) {
            out.push(copy);
        }
    }
    out
}

/// The registry entries' paths, or `Err(missing)`: `missing` is true when no copy of the file exists.
fn read_registry(path: &str) -> Result<Vec<String>, (&'static str, bool)> {
    let mut entries = Vec::new();
    let mut readable = 0;
    let mut missing = true;
    for file in app_folder_copies(path) {
        let text = match fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(("no readable app worktree registry", false)),
        };
        let Some(parsed) = parse(&text) else {
            return Err(("no readable app worktree registry", false));
        };
        missing = false;
        let worktrees = parsed.get("worktrees");
        if parsed.get("schemaVersion").and_then(Json::as_int) != Some(2)
            || !worktrees.is_some_and(Json::is_object)
        {
            return Err(("unknown app worktree registry schema", false));
        }
        readable += 1;
        for e in worktrees.map(Json::values).unwrap_or_default() {
            if let Some(p) = e.get("path").and_then(Json::as_str) {
                entries.push(p.to_string());
            }
        }
    }
    if readable == 0 {
        return Err(("no readable app worktree registry", missing));
    }
    Ok(entries)
}

/// The keys of a record the reader needs. Every other value (a record holds up to a megabyte of settings and
/// snapshots) is skipped over without being built.
const WANTED: [&str; 8] = [
    "cwd",
    "worktreePath",
    "originCwd",
    "sessionId",
    "cliSessionId",
    "isArchived",
    "spawnedFrom",
    "btwLoweredFrom",
];

/// A reader of one record that never holds more than its small buffer: a record is up to a megabyte, and only a few
/// of its values are wanted. While `cap` is set, every byte taken is also copied to it.
struct Src<R: std::io::Read> {
    r: std::io::BufReader<R>,
    cap: Option<Vec<u8>>,
}

impl<R: std::io::Read> Src<R> {
    fn new(r: R) -> Self {
        Src {
            r: std::io::BufReader::with_capacity(32 * 1024, r),
            cap: None,
        }
    }

    fn peek(&mut self) -> Option<u8> {
        use std::io::BufRead;
        self.r.fill_buf().ok().and_then(|b| b.first().copied())
    }

    fn bump(&mut self) -> Option<u8> {
        use std::io::BufRead;
        let c = self.peek()?;
        self.r.consume(1);
        if let Some(v) = self.cap.as_mut() {
            v.push(c);
        }
        Some(c)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.bump();
        }
    }

    /// Hands `f` the buffered bytes, again and again, until it says it is done. `f` gives how many bytes it used and
    /// whether the thing it passes over ended; a chunk it does not finish must be used whole. `None` at the end of the
    /// record inside the thing. Working a buffer at a time, not a byte at a time, keeps the CPU of a megabyte record low.
    fn chunks(&mut self, mut f: impl FnMut(&[u8]) -> (usize, bool)) -> Option<()> {
        use std::io::BufRead;
        loop {
            let (used, done) = {
                let buf = self.r.fill_buf().ok()?;
                if buf.is_empty() {
                    return None;
                }
                let (used, done) = f(buf);
                if let Some(v) = self.cap.as_mut() {
                    v.extend_from_slice(&buf[..used]);
                }
                (used, done)
            };
            self.r.consume(used);
            if done {
                return Some(());
            }
        }
    }

    /// Past the rest of a string whose opening quote is already taken.
    fn string_rest(&mut self) -> Option<()> {
        let mut esc = false;
        self.chunks(|b| {
            let mut i = 0;
            while i < b.len() {
                if esc {
                    esc = false;
                    i += 1;
                    continue;
                }
                match b[i..].iter().position(|&c| c == b'"' || c == b'\\') {
                    None => return (b.len(), false),
                    Some(p) => {
                        i += p;
                        if b[i] == b'"' {
                            return (i + 1, true);
                        }
                        esc = true;
                        i += 1;
                    }
                }
            }
            (b.len(), false)
        })
    }

    /// Past the value that starts here.
    fn value(&mut self) -> Option<()> {
        match self.peek()? {
            b'"' => {
                self.bump();
                self.string_rest()
            }
            b'{' | b'[' => {
                let (mut depth, mut in_str, mut esc) = (0usize, false, false);
                self.chunks(|b| {
                    let mut i = 0;
                    while i < b.len() {
                        if esc {
                            esc = false;
                            i += 1;
                        } else if in_str {
                            match b[i..].iter().position(|&c| c == b'"' || c == b'\\') {
                                None => return (b.len(), false),
                                Some(p) => {
                                    i += p;
                                    if b[i] == b'"' {
                                        in_str = false;
                                    } else {
                                        esc = true;
                                    }
                                    i += 1;
                                }
                            }
                        } else {
                            match b[i..]
                                .iter()
                                .position(|&c| matches!(c, b'"' | b'{' | b'[' | b'}' | b']'))
                            {
                                None => return (b.len(), false),
                                Some(p) => {
                                    i += p;
                                    match b[i] {
                                        b'"' => in_str = true,
                                        b'{' | b'[' => depth += 1,
                                        _ => {
                                            depth -= 1;
                                            if depth == 0 {
                                                return (i + 1, true);
                                            }
                                        }
                                    }
                                    i += 1;
                                }
                            }
                        }
                    }
                    (b.len(), false)
                })
            }
            _ => {
                let mut n = 0;
                while !matches!(
                    self.peek(),
                    None | Some(b',' | b'}' | b']' | b' ' | b'\n' | b'\r' | b'\t')
                ) {
                    self.bump();
                    n += 1;
                }
                (n > 0).then_some(())
            }
        }
    }

    /// The bytes of the next thing `f` passes over.
    fn taking(&mut self, f: impl FnOnce(&mut Self) -> Option<()>) -> Option<Vec<u8>> {
        self.cap = Some(Vec::new());
        let done = f(self);
        let got = self.cap.take();
        done.and(got)
    }
}

/// The wanted top-level values of the object in `b`, as `(key, value)`; `None` when it is not one JSON object. The
/// bytes are read through a small buffer, so a megabyte of settings and snapshots costs no more than a few kilobytes.
fn top_level<R: std::io::Read>(r: R) -> Option<Vec<(String, Json)>> {
    let mut s = Src::new(r);
    s.skip_ws();
    if s.peek() != Some(b'{') {
        // Not an object: it names nothing, but it must still be JSON.
        let mut rest = Vec::new();
        std::io::Read::read_to_end(&mut s.r, &mut rest).ok()?;
        return parse(std::str::from_utf8(&rest).ok()?).map(|_| Vec::new());
    }
    s.bump();
    s.skip_ws();
    let mut out: Vec<(String, Json)> = Vec::new();
    if s.peek() == Some(b'}') {
        s.bump();
        s.skip_ws();
        return s.peek().is_none().then_some(out);
    }
    loop {
        if s.peek() != Some(b'"') {
            return None;
        }
        let key = s.taking(|s| {
            s.bump();
            s.string_rest()
        })?;
        s.skip_ws();
        if s.bump()? != b':' {
            return None;
        }
        s.skip_ws();
        let wanted = std::str::from_utf8(&key[1..key.len() - 1])
            .ok()
            .filter(|k| WANTED.contains(k) && !out.iter().any(|(o, _)| o == k))
            .map(str::to_string);
        // A key with an escape in it is no wanted key; the value is still checked to end properly.
        if let Some(k) = wanted {
            let raw = s.taking(|s| s.value())?;
            out.push((k, parse(std::str::from_utf8(&raw).ok()?)?));
        } else {
            s.value()?;
        }
        s.skip_ws();
        match s.bump()? {
            b',' => s.skip_ws(),
            b'}' => {
                s.skip_ws();
                return s.peek().is_none().then_some(out);
            }
            _ => return None,
        }
    }
}

/// The wanted values of the record at `file`.
fn read_fields(file: &str) -> Result<Json, OwnerError> {
    let f = fs::File::open(file).map_err(|_| OwnerError::new("a session record cannot be read"))?;
    top_level(f)
        .map(Json::Obj)
        .ok_or_else(|| OwnerError::new("a session record is not JSON"))
}

fn text_of(r: &Json, k: &str) -> Option<String> {
    r.get(k)
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// A record's flags: archived, and a side chat (archived while it runs, in its parent's folder).
fn flags_of(r: &Json) -> (bool, bool) {
    let spawned = r.get("spawnedFrom");
    let archived = r.get("isArchived").is_some_and(Json::is_true);
    let side = spawned.is_some_and(|s| {
        s.get("sideSession").is_some_and(Json::is_true) || s.get("btw").is_some_and(Json::is_true)
    }) || r.get("btwLoweredFrom").is_some();
    (archived, side)
}

/// What the short numbers are asked with: the CLI session, then each working folder, joined by a NUL. `None` when the
/// record has no CLI session.
fn asked_of(r: &Json) -> Option<String> {
    let mut asked = text_of(r, "cliSessionId")?;
    for k in ["cwd", "originCwd"] {
        if let Some(c) = text_of(r, k) {
            asked.push('\0');
            asked.push_str(&c);
        }
    }
    Some(asked)
}

fn cut_record(file: &str) -> Result<Record, OwnerError> {
    let r = read_fields(file)?;
    let (archived, side) = flags_of(&r);
    let part = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (asked_of(&r), archived, side).hash(&mut h);
        h.finish()
    };
    // An archived side chat names nothing: it is archived while it runs, in its parent's folder.
    if archived && side {
        return Ok(Record::new(&[], &[], &[], part, archived, side));
    }
    let (mut keys, mut above) = (Vec::new(), Vec::new());
    for k in ["cwd", "worktreePath", "originCwd"] {
        let Some(path) = text_of(&r, k) else { continue };
        for key in path_keys(&path) {
            keys.push(hashed(&key));
            if !archived {
                above.extend(with_parents(&key).iter().map(|p| hashed(p)));
            }
        }
    }
    above.sort_unstable();
    above.dedup();
    let ids: Vec<u64> = ["sessionId", "cliSessionId"]
        .iter()
        .filter_map(|k| text_of(&r, k))
        .map(|id| hashed(&id))
        .collect();
    Ok(Record::new(&keys, &above, &ids, part, archived, side))
}

/// What the short numbers are asked with for each record that can name one (not an archived side chat), and whether the
/// record is archived. Read from the records again, one at a time and in no order: only a short number asks for it.
fn read_shorts(dirs: &[String]) -> Vec<(String, bool)> {
    fn walk(d: &str, depth: u32, out: &mut Vec<(String, bool)>) {
        let base = under(d);
        let Ok(ents) = fs::read_dir(d) else { return };
        for e in ents.flatten() {
            let Ok(name) = e.file_name().into_string() else {
                continue;
            };
            let p = format!("{base}{name}");
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() && depth > 0 {
                walk(&p, depth - 1, out);
            } else if ft.is_file() && name.ends_with(".json") {
                let Ok(r) = read_fields(&p) else { continue };
                let (archived, side) = flags_of(&r);
                if let Some(asked) = asked_of(&r).filter(|_| !(archived && side)) {
                    out.push((asked, archived));
                }
            }
        }
    }
    let mut out = Vec::new();
    for d in dirs {
        walk(d, 4, &mut out);
    }
    out
}

/// Brings the cache's records up to date with `dirs` and says whether any changed. In file event mode, once in step with
/// the stream, only the records it named are read again, and a quiet look touches no folder.
/// The hash of what says a record file changed: its times and its size.
fn file_key(md: &fs::Metadata) -> u64 {
    path_id(&format!("{}.{}:{}", md.mtime(), md.mtime_nsec(), md.len()))
}

fn read_records(dirs: &[String], cache: &mut DesktopCache) -> Result<bool, OwnerError> {
    let in_step = cache.events.as_ref().is_some_and(|ev| {
        ev.synced && ev.dirs.len() == dirs.len() && ev.dirs.iter().zip(dirs).all(|(d, g)| &d.0 == g)
    });
    if !in_step {
        let mut pairs = Vec::new();
        let mut all_watched = cache.events.is_some();
        if let Some(ev) = cache.events.as_mut() {
            ev.synced = false;
            ev.dirty.clear();
            for d in dirs {
                match fs::canonicalize(d)
                    .ok()
                    .and_then(|p| p.to_str().map(str::to_string))
                {
                    Some(real)
                        if ev
                            .watched
                            .iter()
                            .any(|w| real == *w || real.starts_with(&format!("{w}/"))) =>
                    {
                        pairs.push((d.clone(), real))
                    }
                    _ => all_watched = false,
                }
            }
            ev.dirs = pairs;
        }
        let changed = walk_records(dirs, cache)?;
        if let Some(ev) = cache.events.as_mut() {
            ev.synced = all_watched;
        }
        return Ok(changed);
    }
    let named: Vec<String> = cache
        .events
        .as_mut()
        .map(|ev| ev.dirty.drain().collect())
        .unwrap_or_default();
    if named.is_empty() {
        cache.looks_trusted += 1;
        return Ok(false);
    }
    let mut vanished = 0;
    for p in named {
        match fs::metadata(&p) {
            Ok(md) if md.is_file() => {
                let (id, key) = (path_id(&p), file_key(&md));
                if cache.records.get(&id).map(|r| r.key) != Some(key) {
                    let dir = dirs
                        .iter()
                        .find(|d| p.starts_with(d.as_str()))
                        .map_or(0, |d| path_id(d));
                    let record = cut_record(&p)?;
                    let parent = Path::new(&p)
                        .parent()
                        .and_then(Path::to_str)
                        .map_or(0, path_id);
                    cache.records.insert(
                        id,
                        Stored {
                            key,
                            dir,
                            parent,
                            record,
                        },
                    );
                }
            }
            _ => {
                if cache.records.remove(&path_id(&p)).is_some()
                    && !cache.records.is_empty()
                    && Path::new(&p).parent().is_some_and(Path::exists)
                {
                    vanished += 1;
                }
            }
        }
    }
    if vanished > 1 {
        cache.vanished = true;
    }
    if cache.vanished {
        return Err(OwnerError::new("several session records vanished at once"));
    }
    Ok(true)
}

/// Every record under each of `dirs`, through the cache. A record that vanished is dropped, and counted.
fn walk_records(dirs: &[String], cache: &mut DesktopCache) -> Result<bool, OwnerError> {
    // The records seen, by the hash of their path: no path is held for the whole walk.
    let mut seen: HashSet<u64> = HashSet::new();
    // The folders the walk read: a record whose folder is not among them went with its folder.
    let mut folders: HashSet<u64> = HashSet::new();
    fn walk(
        d: &str,
        home: u64,
        depth: u32,
        cache: &mut DesktopCache,
        seen: &mut HashSet<u64>,
        folders: &mut HashSet<u64>,
    ) -> Result<(), OwnerError> {
        let base = under(d);
        let here = path_id(d.trim_end_matches('/'));
        let ents =
            fs::read_dir(d).map_err(|_| OwnerError::new("a session folder cannot be read"))?;
        folders.insert(here);
        for e in ents.flatten() {
            let Ok(name) = e.file_name().into_string() else {
                continue;
            };
            let p = format!("{base}{name}");
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() && depth > 0 {
                walk(&p, home, depth - 1, cache, seen, folders)?;
            } else if ft.is_file() && name.ends_with(".json") {
                let md = fs::metadata(&p)
                    .map_err(|_| OwnerError::new("a session record cannot be read"))?;
                let (id, key) = (path_id(&p), file_key(&md));
                if cache.records.get(&id).map(|r| r.key) != Some(key) {
                    let record = cut_record(&p)?;
                    cache.records.insert(
                        id,
                        Stored {
                            key,
                            dir: home,
                            parent: here,
                            record,
                        },
                    );
                }
                seen.insert(id);
            }
        }
        Ok(())
    }
    // No folder: the app holds no session here, and nothing is taken as vanished.
    for dir in dirs {
        if Path::new(dir).exists() {
            walk(dir, path_id(dir), 4, cache, &mut seen, &mut folders)?;
        }
    }
    let mut vanished = 0;
    let listed: HashSet<u64> = dirs.iter().map(String::as_str).map(path_id).collect();
    // A record of a folder this look lists that the walk did not see is gone. A whole account folder that went (a
    // sign-out) is not a vanished record, so `seen` empty counts none.
    let gone: Vec<u64> = cache
        .records
        .iter()
        .filter(|(id, r)| !seen.contains(id) && listed.contains(&r.dir))
        .map(|(id, _)| *id)
        .collect();
    for id in gone {
        let parent_is_there = cache
            .records
            .get(&id)
            .is_some_and(|r| folders.contains(&r.parent));
        if !seen.is_empty() && parent_is_there {
            vanished += 1;
        }
        cache.records.remove(&id);
    }
    // Several at once look like the app's trouble, not the person's: nothing is answered for.
    if vanished > 1 {
        cache.vanished = true;
    }
    if cache.vanished {
        return Err(OwnerError::new("several session records vanished at once"));
    }
    Ok(true)
}

/// `path` and each folder above it.
fn with_parents(path: &str) -> Vec<String> {
    let mut out = vec![path.to_string()];
    let mut p = path;
    while let Some(i) = p.rfind('/') {
        p = &p[..i];
        out.push(if p.is_empty() {
            "/".to_string()
        } else {
            p.to_string()
        });
        if p.is_empty() {
            break;
        }
    }
    out
}

/// The key the short numbers of the app sessions are kept under between looks.
const KEY: &str = "desktop-short";

pub struct DesktopOwner {
    built: Rc<Built>,
    dirs: Vec<String>,
    listed: Hashes,
    short: Option<Rc<HashMap<String, bool>>>,
    transcripts: Rc<RefCell<Transcripts>>,
}

fn note(map: &mut HashMap<String, bool>, key: String, open: bool) {
    let was = map.get(&key) == Some(&true);
    map.insert(key, open || was);
}

/// The tables of every record, in the order of their path hashes.
fn build(cache: &DesktopCache) -> Built {
    let mut files: Vec<&u64> = cache.records.keys().collect();
    files.sort_unstable();
    let (mut n_ids, mut n_paths, mut n_above) = (0, 0, 0);
    for s in cache.records.values() {
        n_ids += s.record.ids().len();
        n_paths += s.record.keys().len();
        n_above += s.record.above().len();
    }
    let mut ids = Vec::with_capacity(n_ids);
    let mut paths = Vec::with_capacity(n_paths);
    let mut above = Vec::with_capacity(n_above);
    let sig = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for f in files {
            let r = &cache.records[f].record;
            r.part.hash(&mut h);
            if r.archived && r.side {
                continue;
            }
            let open = u64::from(!r.archived);
            ids.extend(r.ids().iter().map(|i| i | open));
            paths.extend(r.keys().iter().map(|k| k | open));
            above.extend_from_slice(r.above());
        }
        h.finish()
    };
    Built {
        by_id: Flags::from(ids),
        by_path: Flags::from(paths),
        above: Hashes::from(above),
        sig,
    }
}

impl DesktopOwner {
    /// `registry_path` is `None` when the app's data folder is not there.
    pub fn new(
        sessions_dir: &str,
        registry_path: Option<&str>,
        cache: &mut DesktopCache,
        transcripts: Rc<RefCell<Transcripts>>,
    ) -> Result<DesktopOwner, OwnerError> {
        let dirs = app_folder_copies(sessions_dir);
        let changed = read_records(&dirs, cache)?;
        let mut listed = Hashes::default();
        if let Some(path) = registry_path {
            match read_registry(path) {
                Ok(paths) => {
                    listed = Hashes::from(
                        paths
                            .iter()
                            .flat_map(|p| path_keys(p))
                            .map(|k| hashed(&k))
                            .collect(),
                    )
                }
                Err((_, true)) => {}
                Err((why, false)) => return Err(OwnerError::new(why)),
            }
        }
        let built = match (&cache.built, changed) {
            (Some(b), false) => Rc::clone(b),
            _ => {
                let b = Rc::new(build(cache));
                cache.built = Some(Rc::clone(&b));
                b
            }
        };
        Ok(DesktopOwner {
            built,
            dirs,
            listed,
            short: None,
            transcripts,
        })
    }

    fn by_short(&mut self, n: &str) -> Option<bool> {
        if self.short.is_none() {
            let sig = self.built.sig;
            let kept = self.transcripts.borrow_mut().derived(KEY, sig);
            let short = kept.unwrap_or_else(|| {
                let mut short = HashMap::new();
                for (asked, archived) in &read_shorts(&self.dirs) {
                    let mut parts = asked.split('\0');
                    let Some(cli) = parts.next() else { continue };
                    let cwds: Vec<String> = parts.map(str::to_string).collect();
                    let answer = self
                        .transcripts
                        .borrow_mut()
                        .short_scratches_shared(cli, &cwds);
                    let (own, every) = (&answer.0, &answer.1);
                    // Every number a session names keeps; only its own, last one can say it is over.
                    if !archived {
                        for number in every {
                            note(&mut short, number.clone(), true);
                        }
                    } else if let Some(own) = own {
                        note(&mut short, own.clone(), false);
                    }
                }
                let short = Rc::new(short);
                self.transcripts
                    .borrow_mut()
                    .keep_derived(KEY, sig, Rc::clone(&short));
                short
            });
            self.short = Some(short);
        }
        self.short.as_ref().and_then(|m| m.get(n).copied())
    }

    pub fn ask(&mut self, item: &Item) -> Answer {
        let keys = path_keys(&item.path);
        let mut found: Vec<Option<bool>> =
            vec![item.id.as_ref().and_then(|id| self.built.by_id.get(id))];
        found.extend(keys.iter().map(|k| self.built.by_path.get(k)));
        if let Some(n) = &item.short_scratch {
            found.push(self.by_short(n));
        }
        if found.contains(&Some(true)) || keys.iter().any(|k| self.built.above.has(k)) {
            return Answer::no("an unarchived app session names it");
        }
        if found.contains(&Some(false)) {
            return Answer::yes();
        }
        if keys.iter().any(|k| self.listed.has(k)) {
            Answer::no("the app's registry names it")
        } else {
            Answer::NotMine
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_is_cut_to_its_wanted_values_through_a_small_buffer() {
        let big = "x".repeat(300_000);
        let text = format!(
            r#"{{"settings":{{"snap":["{big}", {{"a":"b\"}}"}}]}},"cwd":"/w/a","isArchived":true,"n":12,"sessionId":"s1"}}"#
        );
        let got = top_level(text.as_bytes()).expect("one object");
        let keys: Vec<&str> = got.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, vec!["cwd", "isArchived", "sessionId"]);
        assert_eq!(got[0].1.as_str(), Some("/w/a"));
    }

    #[test]
    fn a_record_that_is_not_one_object_is_refused() {
        assert!(top_level(&b"{\"cwd\":\"/w\"} {}"[..]).is_none());
        assert!(top_level(&b"{\"cwd\":\"/w\""[..]).is_none());
        assert!(top_level(&b"{\"cwd\" \"/w\"}"[..]).is_none());
        assert!(top_level(&b"[1,2]"[..]).is_some());
        assert!(top_level(&b"{}"[..]).is_some());
        assert!(top_level(&b"nope"[..]).is_none());
    }
}
