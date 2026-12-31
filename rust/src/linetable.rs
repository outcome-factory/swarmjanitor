//! The verdict index's lines, kept in the file and not in memory: a hash table of fixed slots that a lookup reads a few
//! slots of. A walk works on a copy of the file (`replace::Draft`) and renames it over the old one at its end.
//!
//! Layout: a 64-byte header, `cap` slots of 56 bytes, then the reasons, one on each line. A header, a length or a slot
//! that does not check out holds nothing.

use crate::replace::Draft;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

/// The layout of the file, and of what a line means. A file of another format is not read.
const MAGIC: &[u8; 8] = b"SJIX 3\n\0";
const HEAD: u64 = 64;
const SLOT: usize = 56;
const MIN_CAP: u32 = 64;
/// Slots read at once while probing.
const PROBE: u32 = 8;
const MAX_LINES: u32 = 200_000;
const MAX_REASONS: usize = 1000;

#[derive(Debug, Clone, Copy, Default)]
pub struct Line {
    pub dev: u64,
    pub ino: u64,
    pub due: i64,
    pub reason: u16,
    pub owner: u8,
    pub question: u8,
    pub pause: bool,
    /// The stamp of a checkout that could not be checked; 0 for every other keep.
    pub stamp: u64,
}

/// A slot as it is in the file. `key` 0 is an empty slot; `seen` is the last walk that used the line.
#[derive(Clone, Copy, Default)]
struct Slot {
    key: u64,
    seen: u32,
    line: Line,
}

fn check(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5u32, |h, b| {
        (h ^ u32::from(*b)).wrapping_mul(0x0100_0193)
    })
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap_or_default())
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap_or_default())
}

impl Slot {
    fn read(b: &[u8]) -> Option<Slot> {
        (u32_at(b, 52) == check(&b[..52])).then(|| Slot {
            key: u64_at(b, 0),
            seen: u32_at(b, 48),
            line: Line {
                dev: u64_at(b, 8),
                ino: u64_at(b, 16),
                due: u64_at(b, 24) as i64,
                stamp: u64_at(b, 32),
                reason: u16::from_le_bytes([b[40], b[41]]),
                owner: b[42],
                question: b[43],
                pause: b[44] == 1,
            },
        })
    }

    fn bytes(&self) -> [u8; SLOT] {
        let mut b = [0; SLOT];
        let l = &self.line;
        for (at, n) in [self.key, l.dev, l.ino, l.due as u64, l.stamp]
            .into_iter()
            .enumerate()
        {
            b[at * 8..at * 8 + 8].copy_from_slice(&n.to_le_bytes());
        }
        b[40..42].copy_from_slice(&l.reason.to_le_bytes());
        b[42..45].copy_from_slice(&[l.owner, l.question, u8::from(l.pause)]);
        b[48..52].copy_from_slice(&self.seen.to_le_bytes());
        let c = check(&b[..52]);
        b[52..56].copy_from_slice(&c.to_le_bytes());
        b
    }
}

pub struct Table {
    path: PathBuf,
    /// The draft this walk writes, or the old file when no draft could be made: then nothing is stored.
    file: Option<File>,
    draft: Option<Draft>,
    pub context: u64,
    /// When a walk last asked everything.
    pub full_at: i64,
    cap: u32,
    used: u32,
    walk: u32,
    reasons: Vec<String>,
    /// Which of the two draft names is in use: a grown table is written beside the one it is read from.
    side: bool,
}

/// The header and the reasons of a whole file of this format.
fn read_head(file: &File) -> Option<Table> {
    let mut h = [0; HEAD as usize];
    file.read_exact_at(&mut h, 0).ok()?;
    let (cap, used, reasons_len) = (u32_at(&h, 24), u32_at(&h, 28), u32_at(&h, 36));
    let slots = u64::from(cap) * SLOT as u64;
    if &h[..8] != MAGIC
        || u32_at(&h, 40) != check(&h[..40])
        || !cap.is_power_of_two()
        || cap < MIN_CAP
        || file.metadata().ok()?.len() != HEAD + slots + u64::from(reasons_len)
    {
        return None;
    }
    let mut text = vec![0; reasons_len as usize];
    file.read_exact_at(&mut text, HEAD + slots).ok()?;
    Some(Table {
        path: PathBuf::new(),
        file: None,
        draft: None,
        context: u64_at(&h, 8),
        full_at: u64_at(&h, 16) as i64,
        cap,
        used,
        walk: u32_at(&h, 32),
        reasons: String::from_utf8(text)
            .ok()?
            .lines()
            .map(str::to_string)
            .collect(),
        side: false,
    })
}

/// An empty draft of `cap` slots beside `path`.
fn draft(path: &Path, side: bool, cap: u32) -> Option<(Draft, File)> {
    let name = if side { "tmp-b" } else { "tmp-a" };
    let (draft, file) = Draft::open(path, name, Some(0o600)).ok()?;
    // Slots are zero until written, which reads as no line.
    file.set_len(HEAD + u64::from(cap) * SLOT as u64).ok()?;
    Some((draft, file))
}

/// Copies the bytes from `from` up to `to`.
fn copy(old: &File, new: &File, from: u64, to: u64) -> std::io::Result<()> {
    let mut buf = [0; 16 * SLOT];
    let mut at = from;
    while at < to {
        let n = (to - at).min(buf.len() as u64) as usize;
        old.read_exact_at(&mut buf[..n], at)?;
        new.write_all_at(&buf[..n], at)?;
        at += n as u64;
    }
    Ok(())
}

impl Table {
    /// The table at `path` for one walk. The lines of another context, or of a file that does not check out, are gone.
    pub fn open(path: &Path, context: u64, now: i64) -> Table {
        let old = File::open(path).ok();
        let held = old
            .as_ref()
            .and_then(read_head)
            .filter(|t| t.context == context);
        let old = old.filter(|_| held.is_some());
        let mut t = held.unwrap_or(Table {
            path: PathBuf::new(),
            file: None,
            draft: None,
            context,
            full_at: now,
            cap: MIN_CAP,
            used: 0,
            walk: 0,
            reasons: Vec::new(),
            side: false,
        });
        t.path = path.to_path_buf();
        t.walk = t.walk.wrapping_add(1).max(1);
        let slots = HEAD + u64::from(t.cap) * SLOT as u64;
        let made = draft(path, false, t.cap).filter(|(_, file)| {
            old.as_ref()
                .is_none_or(|old| copy(old, file, HEAD, slots).is_ok())
        });
        match made {
            Some((d, file)) => (t.draft, t.file) = (Some(d), Some(file)),
            // No room for a copy: the old lines still answer.
            None => t.file = old,
        }
        t
    }

    pub fn reason(&self, i: u16) -> Option<&String> {
        self.reasons.get(usize::from(i))
    }

    /// The number of the reason `why`, added when new; `None` when it cannot be kept.
    pub fn reason_of(&mut self, why: &str) -> Option<u16> {
        if let Some(i) = self.reasons.iter().position(|r| r == why) {
            return Some(i as u16);
        }
        if why.contains(['\n', '\r']) || self.reasons.len() >= MAX_REASONS {
            return None;
        }
        self.reasons.push(why.to_string());
        Some(self.reasons.len() as u16 - 1)
    }

    /// The slots from `at` to the next probe window or the end of the table.
    fn window(&self, at: u32) -> Option<([u8; PROBE as usize * SLOT], u32)> {
        let n = PROBE.min(self.cap - at);
        let mut buf = [0; PROBE as usize * SLOT];
        let from = HEAD + u64::from(at) * SLOT as u64;
        self.file
            .as_ref()?
            .read_exact_at(&mut buf[..n as usize * SLOT], from)
            .ok()?;
        Some((buf, n))
    }

    /// Where `key` is (`Ok`), or where it can be put (`Err`): a dead line's slot before the first empty one, which the
    /// flag says.
    fn find(&self, key: u64, now: i64) -> Option<Result<(u32, Slot), (u32, bool)>> {
        let mut at = (key % u64::from(self.cap)) as u32;
        let mut free = None;
        let mut left = self.cap;
        while left > 0 {
            let (buf, n) = self.window(at)?;
            let n = n.min(left);
            for i in 0..n {
                let b = &buf[i as usize * SLOT..][..SLOT];
                if b.iter().all(|x| *x == 0) {
                    return Some(Err(free.map_or((at + i, true), |f| (f, false))));
                }
                match Slot::read(b) {
                    Some(s) if s.key == key => return Some(Ok((at + i, s))),
                    Some(s) if s.seen == self.walk || s.line.due > now => {}
                    _ => free = free.or(Some(at + i)),
                }
            }
            left -= n;
            at = (at + n) % self.cap;
        }
        free.map(|f| Err((f, false)))
    }

    fn put(&self, at: u32, slot: &Slot) {
        if let (Some(f), Some(_)) = (&self.file, &self.draft) {
            // A slot that cannot be written holds nothing: its check fails.
            let _ = f.write_all_at(&slot.bytes(), HEAD + u64::from(at) * SLOT as u64);
        }
    }

    pub fn get(&self, key: u64) -> Option<Line> {
        match self.find(key.max(1), 0)? {
            Ok((_, s)) => Some(s.line),
            Err(_) => None,
        }
    }

    /// Notes that this walk used the line.
    pub fn touch(&self, key: u64) {
        if let Some(Ok((at, mut s))) = self.find(key.max(1), 0) {
            s.seen = self.walk;
            self.put(at, &s);
        }
    }

    pub fn insert(&mut self, key: u64, line: Line, now: i64) {
        if self.draft.is_none() {
            return;
        }
        if (u64::from(self.used) + 1) * 10 > u64::from(self.cap) * 7 {
            self.grow(now);
        }
        let key = key.max(1);
        let slot = Slot {
            key,
            seen: self.walk,
            line,
        };
        match self.find(key, now) {
            Some(Ok((at, _))) | Some(Err((at, false))) => self.put(at, &slot),
            Some(Err((at, true))) if self.used < MAX_LINES => {
                self.put(at, &slot);
                self.used += 1;
            }
            _ => {}
        }
    }

    pub fn remove(&mut self, key: u64) {
        if let Some(Ok((at, mut s))) = self.find(key.max(1), 0) {
            (s.seen, s.line.due) = (0, 0);
            self.put(at, &s);
        }
    }

    /// Every line of the table still in use.
    fn each_live(&self, now: i64, mut with: impl FnMut(Slot)) {
        let mut at = 0;
        while at < self.cap {
            let Some((buf, n)) = self.window(at) else {
                return;
            };
            for b in buf.as_chunks::<SLOT>().0.iter().take(n as usize) {
                if let Some(s) = Slot::read(b) {
                    if s.key != 0 && (s.seen == self.walk || s.line.due > now) {
                        with(s);
                    }
                }
            }
            at += n;
        }
    }

    /// Moves the lines in use to a table with room for twice as many.
    fn grow(&mut self, now: i64) {
        let mut live = 0u32;
        self.each_live(now, |_| live += 1);
        let cap = (live.min(MAX_LINES) * 2 + 2)
            .next_power_of_two()
            .max(MIN_CAP);
        let Some((d, file)) = draft(&self.path, !self.side, cap) else {
            return;
        };
        let mut next = Table {
            path: self.path.clone(),
            file: Some(file),
            draft: Some(d),
            context: self.context,
            full_at: self.full_at,
            cap,
            used: 0,
            walk: self.walk,
            reasons: Vec::new(),
            side: !self.side,
        };
        self.each_live(now, |s| {
            if let Some(Err((at, _))) = next.find(s.key, now) {
                next.put(at, &s);
                next.used += 1;
            }
        });
        next.reasons = std::mem::take(&mut self.reasons);
        *self = next;
    }

    /// Writes the reasons and the header and puts the draft in the old file's place. A table that cannot be written
    /// leaves the old one: its lines are still keeps with their own due times.
    pub fn commit(self) {
        let (Some(file), Some(draft)) = (self.file, self.draft) else {
            return;
        };
        let text: String = self.reasons.iter().flat_map(|r| [r, "\n"]).collect();
        let slots = HEAD + u64::from(self.cap) * SLOT as u64;
        let mut h = [0; HEAD as usize];
        h[..8].copy_from_slice(MAGIC);
        h[8..16].copy_from_slice(&self.context.to_le_bytes());
        h[16..24].copy_from_slice(&self.full_at.to_le_bytes());
        for (at, n) in [
            (24, self.cap),
            (28, self.used),
            (32, self.walk),
            (36, text.len() as u32),
        ] {
            h[at..at + 4].copy_from_slice(&n.to_le_bytes());
        }
        let c = check(&h[..40]);
        h[40..44].copy_from_slice(&c.to_le_bytes());
        if file.write_all_at(text.as_bytes(), slots).is_ok() && file.write_all_at(&h, 0).is_ok() {
            let _ = draft.commit();
        }
    }
}
