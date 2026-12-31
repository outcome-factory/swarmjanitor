//! The scratch numbers read from each transcript, kept across restarts beside the folder list, so a restart reads only
//! what each file gained. A kept row is used only while its file is still the one read: the same inode, no shorter, and
//! the same bytes just before the place the read stopped. A row written by another build of the engine is read again,
//! since the parser may differ. Anything else unread or broken is read from the file.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// What a past look read of one transcript for short scratch numbers. `all` is the numbers joined by commas (one
/// allocation, digits only), and `own` is the place of the session's own number in it (it is always one of them), so no
/// number is kept twice.
pub(super) struct ShortHit {
    pub at: u64,
    pub own: Option<u32>,
    pub all: Box<str>,
    /// The file the row was read from, as `mark` says it.
    pub mark: u64,
    /// The day the row was last used, so rows of transcripts long gone leave the file.
    pub day: u16,
    /// Read, or checked against its file, by this process.
    pub checked: bool,
    /// Some of it was read before this process started (kept in the file): it never lets a folder go alone.
    pub saved: bool,
}

const MAGIC: &[u8] = b"sj-answers-1\n";
/// How long a row no look used stays in the file, in days.
const UNUSED_DAYS: u16 = 30;
/// The bytes before the place a read stopped that must be unchanged.
const TAIL: u64 = 64;

pub(super) fn today() -> u16 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| (d.as_secs() / 86_400) as u16)
}

/// What names the file `path` as read up to `at`: its inode and the bytes before `at`. `None` when it cannot be read or
/// is shorter than `at`.
pub(super) fn mark(path: &str, at: u64) -> Option<u64> {
    let mut f = File::open(path).ok()?;
    let m = f.metadata().ok()?;
    if m.len() < at {
        return None;
    }
    let n = at.min(TAIL);
    f.seek(SeekFrom::Start(at - n)).ok()?;
    let mut buf = [0u8; TAIL as usize];
    let buf = &mut buf[..n as usize];
    f.read_exact(buf).ok()?;
    let tail = super::fnv1a(&String::from_utf8_lossy(buf));
    Some(tail ^ m.ino().wrapping_mul(0x9e37_79b9_7f4a_7c15))
}

/// The build of the running engine: the size and change time of its program.
fn build() -> u64 {
    std::env::current_exe()
        .and_then(std::fs::metadata)
        .map_or(0, |m| {
            m.len() ^ (m.mtime() as u64).wrapping_mul(0x0100_0000_01b3) ^ (m.mtime_nsec() as u64)
        })
}

/// Reads the rows of `file` into `rows`, none of them checked. A missing, cut or other-build file adds what is whole.
pub(super) fn load(file: &Path, rows: &mut HashMap<u64, ShortHit>) {
    let Ok(f) = File::open(file) else { return };
    let mut r = BufReader::new(f);
    let mut head = [0u8; 13 + 8];
    if r.read_exact(&mut head).is_err()
        || &head[..13] != MAGIC
        || head[13..] != build().to_le_bytes()
    {
        return;
    }
    let mut row = [0u8; 8 + 8 + 8 + 2 + 4 + 2];
    while r.read_exact(&mut row).is_ok() {
        let word = |i: usize| u64::from_le_bytes(row[i..i + 8].try_into().unwrap_or_default());
        let own = u32::from_le_bytes(row[26..30].try_into().unwrap_or_default());
        let len = usize::from(u16::from_le_bytes(
            row[30..32].try_into().unwrap_or_default(),
        ));
        let mut all = vec![0u8; len];
        if r.read_exact(&mut all).is_err() {
            return;
        }
        let Ok(all) = String::from_utf8(all) else {
            return;
        };
        rows.entry(word(0)).or_insert(ShortHit {
            at: word(8),
            mark: word(16),
            day: u16::from_le_bytes([row[24], row[25]]),
            own: (own != u32::MAX).then_some(own),
            all: all.into(),
            checked: false,
            saved: true,
        });
    }
}

/// Writes the rows to `file`, through a temporary file and a rename.
pub(super) fn save(file: &Path, rows: &HashMap<u64, ShortHit>) -> std::io::Result<()> {
    let oldest = today().saturating_sub(UNUSED_DAYS);
    crate::replace::replace_private(file, |out| {
        out.write_all(MAGIC)?;
        out.write_all(&build().to_le_bytes())?;
        for (key, h) in rows.iter().filter(|(_, h)| h.day >= oldest) {
            let Ok(len) = u16::try_from(h.all.len()) else {
                continue;
            };
            for word in [*key, h.at, h.mark] {
                out.write_all(&word.to_le_bytes())?;
            }
            out.write_all(&h.day.to_le_bytes())?;
            out.write_all(&h.own.unwrap_or(u32::MAX).to_le_bytes())?;
            out.write_all(&len.to_le_bytes())?;
            out.write_all(h.all.as_bytes())?;
        }
        Ok(())
    })
}
