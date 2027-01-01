//! What changed while the engine was off. After each timed walk the loop keeps the event id read before it, with the
//! walk roots (`walk-replay.bin`). The first walk after a start asks FSEvents for the folders that changed since that
//! id: the verdicts kept for them are due again and the list of repositories looks at them. Whenever the history cannot
//! be trusted, everything under the roots counts as lost.
//!
//! Nothing is removed from this: each walk finds its candidates on the disk and a removal takes a fresh look.

use crate::events::{Dirty, Queue, DROPPED, MAX_DIRTY, MUST_SCAN_SUB_DIRS};
use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Instant;

/// The file of the settings folder that holds the event id and the roots.
pub const STATE_FILE: &str = "walk-replay.bin";
const MAGIC: &[u8; 4] = b"SJRP";
/// The layout of the file. A file of another layout is not read.
pub const VERSION: u32 = 3;
/// The most seconds the history may take (one stream for each root, one after another, about 0.17 s each). Past it everything counts as lost.
const WAIT_S: u64 = 30;

// Flags of FSEvents.h, beside the ones `events` names.
const IDS_WRAPPED: u32 = 0x08;
const HISTORY_DONE: u32 = 0x10;
const ROOT_CHANGED: u32 = 0x20;
const MOUNTS: u32 = 0x40 | 0x80;

/// Why everything counts as lost at a start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Full {
    NoState,
    Corrupt,
    Version,
    Roots,
    NoDatabase,
    Database,
    IdsWrapped,
    MustScanSubDirs,
    Dropped,
    RootChanged,
    Mount,
    TooMany,
    Timeout,
    NoStream,
}

impl Full {
    pub fn why(self) -> &'static str {
        match self {
            Full::NoState => "no stored event id",
            Full::Corrupt => "the state file is corrupt",
            Full::Version => "the state file is of another format",
            Full::Roots => "the walk roots changed",
            Full::NoDatabase => "a volume keeps no event history",
            Full::Database => "the event history is not the stored one",
            Full::IdsWrapped => "the event ids wrapped",
            Full::MustScanSubDirs => "the history says to scan below a folder",
            Full::Dropped => "events were dropped",
            Full::RootChanged => "a walk root was moved",
            Full::Mount => "a volume was mounted or unmounted",
            Full::TooMany => "too many folders changed",
            Full::Timeout => "the history took too long",
            Full::NoStream => "the event stream did not start",
        }
    }
}

/// One walk root as it was: its path, the history of its volume and which folder it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    pub path: String,
    pub database: [u8; 16],
    pub dev: u64,
    pub ino: u64,
}

/// What a walk is good for: it saw every change up to `event_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    pub event_id: u64,
    pub roots: Vec<Root>,
}

/// The roots as they are now; `Err` when a volume keeps no history. A root that is not there is left out, so its
/// coming or going is a change of the roots.
pub fn roots_now(
    roots: &[String],
    database: &dyn Fn(u64) -> Option<[u8; 16]>,
) -> Result<Vec<Root>, Full> {
    roots
        .iter()
        .filter_map(|r| std::fs::symlink_metadata(r).ok().map(|m| (r, m)))
        .map(|(r, m)| {
            Ok(Root {
                path: r.clone(),
                database: database(m.dev()).ok_or(Full::NoDatabase)?,
                dev: m.dev(),
                ino: m.ino(),
            })
        })
        .collect()
}

/// Whether the history since `stored` may be asked for.
pub fn usable(stored: &Mark, now: &[Root], current_id: u64) -> Result<(), Full> {
    let same_place = |a: &Root, b: &Root| (&a.path, a.dev, a.ino) == (&b.path, b.dev, b.ino);
    if stored.roots.len() != now.len()
        || !stored.roots.iter().zip(now).all(|(a, b)| same_place(a, b))
    {
        Err(Full::Roots)
    } else if stored.roots.iter().zip(now).any(|(a, b)| a != b) {
        Err(Full::Database)
    } else if stored.event_id == 0 {
        Err(Full::NoState)
    } else if stored.event_id > current_id {
        Err(Full::IdsWrapped)
    } else {
        Ok(())
    }
}

/// The history as it arrives. Only folders under `under` (the walk roots) are kept.
pub struct History {
    under: Vec<String>,
    queue: Queue,
    full: Option<Full>,
}

impl History {
    pub fn new(under: Vec<String>) -> History {
        History {
            under,
            queue: Queue::with_limit(MAX_DIRTY),
            full: None,
        }
    }

    /// One event of the replay. True when nothing more is needed: the history ended or cannot be used.
    pub fn push(&mut self, path: &str, flags: u32) -> bool {
        let bad = [
            (DROPPED, Full::Dropped),
            (IDS_WRAPPED, Full::IdsWrapped),
            (ROOT_CHANGED, Full::RootChanged),
            (MOUNTS, Full::Mount),
            (MUST_SCAN_SUB_DIRS, Full::MustScanSubDirs),
        ];
        if self.full.is_none() {
            self.full = bad.iter().find(|(f, _)| flags & f != 0).map(|b| b.1);
        }
        if flags & HISTORY_DONE != 0 {
            return true;
        }
        if self.full.is_none() && self.under.iter().any(|r| Path::new(path).starts_with(r)) {
            self.queue.push(path, 0);
        }
        self.full.is_some()
    }

    /// The folders that changed, or why the history cannot be used.
    pub fn end(mut self) -> Result<Vec<String>, Full> {
        let dirty = self.queue.take();
        match self.full {
            Some(why) => Err(why),
            None if dirty.rescan => Err(Full::TooMany),
            None => Ok(dirty.folders),
        }
    }
}

/// One batch of the history for a root: each event's path and flags.
pub type Batch<'a> = &'a [(&'a str, u32)];
/// What a stream calls with each batch.
pub type Sink = Box<dyn FnMut(Batch<'_>) + Send>;

/// The folders under `under` that changed since the event id `since`. Each root gets a stream of its own, opened by
/// `open` and dropped when that root's history ends, before the next root's opens: a process may hold only so many
/// streams at once (about 67 under launchd on the dev Mac), and the live watch already holds one for each root, so
/// streams for every root together would fail to start. A root whose stream cannot start, or any history that cannot
/// be trusted, is `Err`, so the walk is a full one and nothing is judged on unread history.
pub fn history_with<S>(
    under: Vec<String>,
    since: u64,
    open: &dyn Fn(&str, u64, Sink) -> Option<S>,
) -> Result<Vec<String>, Full> {
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;
    if under.is_empty() {
        return Ok(Vec::new());
    }
    let kept = Arc::new(Mutex::new(Some(History::new(under.clone()))));
    let end = Instant::now() + Duration::from_secs(WAIT_S);
    let mut late = false;
    for root in &under {
        let into = kept.clone();
        let (tx, rx) = mpsc::channel();
        let mut ended = false;
        let sink: Sink = Box::new(move |events| {
            let Ok(mut h) = into.lock() else { return };
            let Some(h) = h.as_mut() else { return };
            for (path, flags) in events {
                if ended {
                    break;
                }
                if h.push(path, *flags) {
                    // This root's history ended, or the history cannot be used.
                    ended = true;
                    let _ = tx.send(());
                }
            }
        });
        let Some(stream) = open(root, since, sink) else {
            return Err(Full::NoStream);
        };
        let left = end.saturating_duration_since(Instant::now());
        let got = rx.recv_timeout(left);
        drop(stream);
        if got.is_err() {
            late = true;
            break;
        }
        let broken = kept
            .lock()
            .ok()
            .and_then(|h| h.as_ref().map(|h| h.full.is_some()))
            .unwrap_or(true);
        if broken {
            break;
        }
    }
    let history = kept.lock().ok().and_then(|mut h| h.take());
    let history = history.ok_or(Full::NoStream)?;
    if late && history.full.is_none() {
        return Err(Full::Timeout);
    }
    history.end()
}

/// The folders under `under` that changed since the event id `since`, from the real stream.
#[cfg(target_os = "macos")]
pub fn history(under: Vec<String>, since: u64) -> Result<Vec<String>, Full> {
    use crate::sys::fsevents::Stream;
    history_with(under, since, &|root, since, mut sink| {
        Stream::replay(
            &[root],
            since,
            0.0,
            Box::new(move |events| {
                let batch: Vec<(&str, u32)> = events.iter().map(|e| (e.path, e.flags)).collect();
                sink(&batch);
            }),
        )
    })
}

#[cfg(not(target_os = "macos"))]
pub fn history(_: Vec<String>, _: u64) -> Result<Vec<String>, Full> {
    Err(Full::NoStream)
}

#[cfg(target_os = "macos")]
fn database_of(dev: u64) -> Option<[u8; 16]> {
    crate::sys::fsevents::database_uuid(dev as i32)
}

#[cfg(not(target_os = "macos"))]
fn database_of(_: u64) -> Option<[u8; 16]> {
    None
}

/// The mark of this moment, to be saved once a walk that starts after it has ended. `None` with no history to replay.
pub fn mark(roots: &[String]) -> Option<Mark> {
    #[cfg(target_os = "macos")]
    let event_id = crate::sys::fsevents::current_event_id();
    #[cfg(not(target_os = "macos"))]
    let event_id = 0;
    let roots = roots_now(roots, &database_of).ok()?;
    Some(Mark { event_id, roots })
}

/// A sum over every byte, so a damaged file is not believed (FNV-1a).
struct Summed<T> {
    inner: T,
    sum: u64,
}

impl<T> Summed<T> {
    fn new(inner: T) -> Summed<T> {
        Summed {
            inner,
            sum: 0xcbf2_9ce4_8422_2325,
        }
    }

    fn add(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.sum = (self.sum ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3);
        }
    }
}

impl<W: Write> Write for Summed<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.add(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<R: Read> Read for Summed<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.add(&buf[..n]);
        Ok(n)
    }
}

fn get<const N: usize>(r: &mut dyn Read) -> io::Result<[u8; N]> {
    let mut b = [0; N];
    r.read_exact(&mut b)?;
    Ok(b)
}

/// Keeps the mark, replacing the file whole.
pub fn save(file: &Path, mark: &Mark) -> io::Result<()> {
    crate::replace::replace_private(file, |w| {
        let mut w = Summed::new(w);
        w.write_all(MAGIC)?;
        w.write_all(&VERSION.to_le_bytes())?;
        w.write_all(&mark.event_id.to_le_bytes())?;
        w.write_all(&(mark.roots.len() as u32).to_le_bytes())?;
        for r in &mark.roots {
            w.write_all(&(r.path.len() as u32).to_le_bytes())?;
            w.write_all(r.path.as_bytes())?;
            w.write_all(&r.database)?;
            w.write_all(&r.dev.to_le_bytes())?;
            w.write_all(&r.ino.to_le_bytes())?;
        }
        let sum = w.sum;
        w.inner.write_all(&sum.to_le_bytes())
    })
}

fn read_mark(r: &mut dyn Read) -> io::Result<Mark> {
    let event_id = u64::from_le_bytes(get(r)?);
    let n = u32::from_le_bytes(get(r)?);
    let mut roots = Vec::new();
    for _ in 0..n {
        let len = u32::from_le_bytes(get(r)?) as usize;
        if len > 4096 {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        let mut path = vec![0; len];
        r.read_exact(&mut path)?;
        roots.push(Root {
            path: String::from_utf8(path)
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?,
            database: get(r)?,
            dev: u64::from_le_bytes(get(r)?),
            ino: u64::from_le_bytes(get(r)?),
        });
    }
    Ok(Mark { event_id, roots })
}

/// Reads the mark back.
pub fn load(file: &Path) -> Result<Mark, Full> {
    let f = File::open(file).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => Full::NoState,
        _ => Full::Corrupt,
    })?;
    let mut r = Summed::new(BufReader::new(f));
    let corrupt = |_: io::Error| Full::Corrupt;
    if &get::<4>(&mut r).map_err(corrupt)? != MAGIC {
        return Err(Full::Corrupt);
    }
    if u32::from_le_bytes(get(&mut r).map_err(corrupt)?) != VERSION {
        return Err(Full::Version);
    }
    let read = read_mark(&mut r).and_then(|mark| {
        let sum = r.sum;
        let kept = u64::from_le_bytes(get(&mut r.inner)?);
        let end = r.inner.read(&mut [0; 1])? == 0;
        Ok((mark, kept == sum && end))
    });
    match read {
        Ok((mark, true)) => Ok(mark),
        _ => Err(Full::Corrupt),
    }
}

/// The reading of the history: the roots and the id to start from.
pub type Ask<'a> = dyn FnMut(Vec<String>, u64) -> Result<Vec<String>, Full> + 'a;

/// Loads the mark and gives the folders that changed since it, or why the history cannot say. `database`,
/// `current_id` and `history` are the Mac's readings, given so a test reaches each case.
pub fn resume(
    file: &Path,
    roots: &[String],
    database: &dyn Fn(u64) -> Option<[u8; 16]>,
    current_id: u64,
    history: &mut Ask<'_>,
) -> Result<Vec<String>, Full> {
    let mark = load(file)?;
    let now = roots_now(roots, database)?;
    usable(&mark, &now, current_id)?;
    history(now.into_iter().map(|r| r.path).collect(), mark.event_id)
}

/// What the replay says in the stream's own words: the folders named, or every root lost.
pub fn dirty(done: Result<Vec<String>, Full>, roots: &[String]) -> Dirty {
    let mut dirty = Dirty {
        replayed: true,
        ..Dirty::default()
    };
    match done {
        Ok(folders) => dirty.folders = folders,
        Err(_) => {
            dirty.rescan = true;
            dirty.lost = roots.to_vec();
        }
    }
    dirty
}

/// What a start learned, with its `replay` log line.
pub struct Started {
    /// `replay` or `lost`.
    pub walk: &'static str,
    pub why: &'static str,
    pub dirty: Dirty,
    pub ms: u64,
}

/// A start that could not replay (`lost`) keeps the mark of its walk's start at once, so a restart that cuts the walk off
/// (a full walk takes long) replays from it rather than counting everything as lost again. A start that replayed keeps
/// its older id, which stays good until a walk ends. What the cut walk had not judged keeps its older verdict: a folder
/// that changed before the mark is kept at most as long as that verdict, and a removal always takes a fresh look.
pub fn keep_at_start(file: &Path, started: &Started, mark: Option<&Mark>) -> io::Result<bool> {
    match mark {
        Some(mark) if started.walk == "lost" && mark.event_id != 0 => {
            save(file, mark).map(|_| true)
        }
        _ => Ok(false),
    }
}

/// The start of a loop: `resume` with the Mac's readings.
pub fn start(file: &Path, roots: &[String]) -> Started {
    #[cfg(target_os = "macos")]
    let current_id = crate::sys::fsevents::current_event_id();
    #[cfg(not(target_os = "macos"))]
    let current_id = 0;
    let t = Instant::now();
    let done = resume(file, roots, &database_of, current_id, &mut history);
    let (walk, why) = match &done {
        Ok(_) => ("replay", "the history since the saved walk"),
        Err(why) => ("lost", why.why()),
    };
    Started {
        walk,
        why,
        dirty: dirty(done, roots),
        ms: t.elapsed().as_millis() as u64,
    }
}
