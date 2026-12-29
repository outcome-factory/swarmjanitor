//! Part 4 (walk): the disk walk and its cache.
//!
//! The walk keeps one record for each folder it saw: the folder's name, its own modification time and where its
//! subtree ends. Folders are stored depth first, children sorted by name, so the children of folder `i` are
//! `i + 1`, then `end[i + 1]`, and so on, and no path is kept: a path is built while the walk goes down. A pass
//! reads one `lstat` for each known folder and opens a folder (`read_dir`) only when its time changed; a pass with
//! nothing changed opens nothing. A folder's time changes when an entry of it is added, removed or renamed, so a
//! file written deeper down is not seen by this pass (docs/rust.md, "Walk pass that reads folder times only").
//!
//! The walk rests as Node does: after each slice of work (`SLICE_MS`) it rests (`WALK_REST_MS`), and it waits
//! while memory is hot, before each folder, so it adds nothing to the pressure. Single thread.

use crate::consts::SLICE_MS;
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How the walk rests. `hot` says memory is hot; `rest` waits one rest. Both are given by the caller, so a test
/// runs the walk with no clock and no sleep.
pub struct Pacer<'a> {
    pub hot: &'a mut dyn FnMut() -> bool,
    pub rest: &'a mut dyn FnMut(),
    pub slice_ms: u64,
    since: Instant,
}

impl<'a> Pacer<'a> {
    pub fn new(hot: &'a mut dyn FnMut() -> bool, rest: &'a mut dyn FnMut()) -> Pacer<'a> {
        Pacer {
            hot,
            rest,
            slice_ms: SLICE_MS,
            since: Instant::now(),
        }
    }

    /// Asked before each folder: waits while memory is hot, and rests once a slice of work is spent.
    pub fn before_folder(&mut self) {
        while (self.hot)() {
            (self.rest)();
            self.since = Instant::now();
        }
        if self.since.elapsed().as_millis() as u64 >= self.slice_ms {
            (self.rest)();
            self.since = Instant::now();
        }
    }
}

/// Entries in one block of a column. A column grows by whole blocks that are never copied or freed, so a tree that
/// is built leaves no vector that doubled and was given back: the heap above the finished tree is its last blocks.
const BLOCK: usize = 8192;
/// Bytes in one block of names. A name never crosses a block (a name is at most `u16::MAX` bytes).
const NAME_BLOCK: usize = 1 << 16;

#[derive(Debug, Default)]
struct Col<T> {
    blocks: Vec<Vec<T>>,
    len: usize,
}

impl<T: Copy> Col<T> {
    fn push(&mut self, v: T) {
        if self.len.is_multiple_of(BLOCK) {
            self.blocks.push(Vec::with_capacity(BLOCK));
        }
        if let Some(b) = self.blocks.last_mut() {
            b.push(v);
        }
        self.len += 1;
    }

    fn get(&self, i: usize) -> T {
        self.blocks[i / BLOCK][i % BLOCK]
    }

    fn set(&mut self, i: usize, v: T) {
        self.blocks[i / BLOCK][i % BLOCK] = v;
    }

    /// Gives back the unused tail of the last block.
    fn shrink(&mut self) {
        if let Some(b) = self.blocks.last_mut() {
            b.shrink_to_fit();
        }
        self.blocks.shrink_to_fit();
    }

    fn bytes(&self) -> usize {
        self.blocks.iter().map(|b| b.capacity()).sum::<usize>() * std::mem::size_of::<T>()
    }
}

/// Where each subtree ends, as how many folders it holds (one byte for each folder). A folder with no subfolder holds
/// 1, so nearly every folder takes the one byte; a subtree of `BIG_SUBTREE` folders or more is written `BIG_SUBTREE`
/// here and its end is kept in `big`, sorted by folder number once the tree is built.
#[derive(Debug, Default)]
struct Ends {
    size: Col<u8>,
    big: Vec<(u32, u32)>,
}

const BIG_SUBTREE: usize = 255;

impl Ends {
    fn push(&mut self) {
        self.size.push(0);
    }

    fn get(&self, i: usize) -> u32 {
        match self.size.get(i) {
            b if (b as usize) < BIG_SUBTREE => (i + b as usize) as u32,
            _ => match self.big.binary_search_by_key(&(i as u32), |e| e.0) {
                Ok(p) => self.big[p].1,
                Err(_) => i as u32 + 1,
            },
        }
    }

    /// Sets the end of folder `i` (once, in any order); `big` is sorted by `shrink`.
    fn set(&mut self, i: usize, end: u32) {
        let n = end as usize - i;
        if n < BIG_SUBTREE {
            self.size.set(i, n as u8);
        } else {
            self.size.set(i, BIG_SUBTREE as u8);
            self.big.push((i as u32, end));
        }
    }

    fn shrink(&mut self) {
        self.size.shrink();
        self.big.sort_unstable();
        self.big.shrink_to_fit();
    }

    fn bytes(&self) -> usize {
        self.size.bytes() + self.big.capacity() * 8
    }
}

/// Names lie end to end inside a block of `NAME_BLOCK` bytes and a name never crosses a block. Each folder keeps the
/// length of its name in one byte (`LONG_NAME` and the name's real length in `long` for a name of 255 bytes or more,
/// such as the root's path); where a name starts is not stored: every `SAMPLE`th folder keeps its start, and a start in
/// between is the sample's start plus the lengths of the names before it (the same rule that places a name in a block).
const SAMPLE: usize = 16;
const LONG_NAME: usize = 255;

#[derive(Debug, Default)]
struct Tree {
    name_len: Col<u8>,
    long: Vec<(u32, u32)>,
    samples: Col<u32>,
    end: Ends,
    mtime: Col<u32>,
    names: Vec<Vec<u8>>,
}

impl Tree {
    fn push(&mut self, name: &str, mtime: u32) -> usize {
        let i = self.mtime.len;
        let b = name.as_bytes();
        if self
            .names
            .last()
            .is_none_or(|l| l.len() + b.len() > NAME_BLOCK)
        {
            self.names.push(Vec::with_capacity(NAME_BLOCK));
        }
        let at = (self.names.len() - 1) * NAME_BLOCK + self.names.last().map_or(0, |l| l.len());
        if let Some(l) = self.names.last_mut() {
            l.extend_from_slice(b);
        }
        if i.is_multiple_of(SAMPLE) {
            self.samples.push(at as u32);
        }
        if b.len() < LONG_NAME {
            self.name_len.push(b.len() as u8);
        } else {
            self.name_len.push(LONG_NAME as u8);
            self.long.push((i as u32, b.len() as u32));
        }
        self.end.push();
        self.mtime.push(mtime);
        i
    }

    fn name_len_of(&self, i: usize) -> usize {
        match self.name_len.get(i) as usize {
            LONG_NAME => self
                .long
                .binary_search_by_key(&(i as u32), |e| e.0)
                .map_or(0, |p| self.long[p].1 as usize),
            n => n,
        }
    }

    /// Where name `i` starts (its block number times `NAME_BLOCK`, plus its place in the block).
    fn name_at(&self, i: usize) -> usize {
        let g = i - i % SAMPLE;
        let mut at = self.samples.get(g / SAMPLE) as usize;
        for j in g..i {
            at += self.name_len_of(j);
            if at % NAME_BLOCK + self.name_len_of(j + 1) > NAME_BLOCK {
                at = (at / NAME_BLOCK + 1) * NAME_BLOCK;
            }
        }
        at
    }

    fn name(&self, i: usize) -> &[u8] {
        let o = self.name_at(i);
        &self.names[o / NAME_BLOCK][o % NAME_BLOCK..o % NAME_BLOCK + self.name_len_of(i)]
    }

    fn children(&self, i: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut j = i + 1;
        while j < self.end.get(i) as usize {
            out.push(j);
            j = self.end.get(j) as usize;
        }
        out
    }

    fn len(&self) -> usize {
        self.mtime.len
    }

    /// Gives back the unused tail of the last block of each column once a tree is built.
    fn shrink(&mut self) {
        self.name_len.shrink();
        self.samples.shrink();
        self.long.shrink_to_fit();
        self.end.shrink();
        self.mtime.shrink();
        if let Some(l) = self.names.last_mut() {
            l.shrink_to_fit();
        }
        self.names.shrink_to_fit();
    }

    /// Bytes this tree holds, for the memory note.
    fn bytes(&self) -> usize {
        self.names.iter().map(|b| b.capacity()).sum::<usize>()
            + self.name_len.bytes()
            + self.samples.bytes()
            + self.long.capacity() * 8
            + self.end.bytes()
            + self.mtime.bytes()
    }
}

/// What one pass found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Pass {
    /// Folders new or with a changed time since the last pass, in walk order (the first pass names every folder).
    pub changed: Vec<String>,
    /// How many folders were new or changed (`pass_with` leaves `changed` empty).
    pub changed_count: usize,
    /// Folders the pass saw.
    pub folders: usize,
    /// Folders it opened with `read_dir`.
    pub opened: usize,
    /// True when the tree grew past the cap, so this root was counted and no tree of it is kept.
    pub over: bool,
}

/// The walk and its cache of folder times.
#[derive(Debug)]
pub struct Walker {
    tree: Tree,
    /// The trees of the other roots this walker has read, one each, so a loop that walks many roots repeats each root
    /// from its own tree. With one tree for all roots, each root evicted the last one's and every timed walk opened
    /// every folder again (17,000 folders, about 70 seconds of CPU each walk, measured on a live Mac).
    shelf: Vec<Tree>,
    cap: usize,
    /// Roots too big for the cap: the time of their last count and the folders it found. A root past the cap has no
    /// tree to repeat from and each pass reads it whole; `pass_root` and `apply_root` read it again only after
    /// `big_repeat`.
    big: Vec<(String, Instant, usize)>,
    big_repeat: Duration,
    /// Where the counts of `big` are kept between two starts (`bigroots.rs`); none keeps them in memory only.
    state: Option<PathBuf>,
}

impl Default for Walker {
    fn default() -> Walker {
        Walker {
            tree: Tree::default(),
            shelf: Vec::new(),
            cap: TREE_CAP,
            big: Vec::new(),
            big_repeat: BIG_REPEAT,
            state: None,
        }
    }
}

/// A folder's time folded to 32 bits (the high half of its nanoseconds xor the low half): half the bytes of the time
/// itself for each folder. Two different times that fold alike would hide one change until the next change of that
/// folder (one in 2^32 for a change); a folder's time never goes unnoticed for any other reason.
fn mtime_ns(m: &fs::Metadata) -> u32 {
    let ns = m
        .mtime()
        .saturating_mul(1_000_000_000)
        .saturating_add(m.mtime_nsec()) as u64;
    (ns ^ (ns >> 32)) as u32
}

impl Walker {
    pub fn new() -> Walker {
        Walker::default()
    }

    /// A walker whose tree keeps at most `cap` folders (a test's small cap).
    pub fn with_cap(cap: usize) -> Walker {
        Walker {
            cap,
            ..Walker::default()
        }
    }

    /// A walker that keeps the counts of its big roots in `file`: a count taken less than `big_repeat` ago, by this
    /// start or an earlier one, is not taken again, so a restart does not read a big root whole.
    pub fn with_state(file: PathBuf) -> Walker {
        let mut w = Walker::default();
        let now = epoch_s();
        for (root, n, at) in crate::bigroots::load(&file) {
            let age = Duration::from_secs(now.saturating_sub(at));
            if age < w.big_repeat {
                if let Some(counted) = Instant::now().checked_sub(age) {
                    w.big.push((root, counted, n));
                }
            }
        }
        w.state = Some(file);
        w
    }

    /// A walker that counts a root past its cap again only after `every` (a test's short wait).
    pub fn with_big_repeat(every: Duration) -> Walker {
        Walker {
            big_repeat: every,
            ..Walker::default()
        }
    }

    /// The folders of a big root counted less than `big_repeat` ago, or `None` when it is to be read.
    fn held(&self, root: &str) -> Option<Pass> {
        self.big
            .iter()
            .find(|(r, at, _)| r == root && at.elapsed() < self.big_repeat)
            .map(|(_, _, n)| Pass {
                folders: *n,
                over: true,
                ..Pass::default()
            })
    }

    fn note_big(&mut self, root: &str, pass: &Pass) {
        let before = self.big.len();
        self.big.retain(|(r, _, _)| r != root);
        let changed = pass.over || self.big.len() != before;
        if pass.over {
            self.big
                .push((root.to_string(), Instant::now(), pass.folders));
        }
        if let Some(file) = self.state.as_ref().filter(|_| changed) {
            let now = epoch_s();
            let counts: Vec<_> = self
                .big
                .iter()
                .map(|(r, at, n)| (r.clone(), *n, now.saturating_sub(at.elapsed().as_secs())))
                .collect();
            let _ = crate::bigroots::store(file, &counts);
        }
    }

    /// `pass_with` for a loop that walks many roots with this one walker: a root past the cap that was counted less
    /// than `big_repeat` ago gives its last count and reads nothing, since a whole read of it costs the same each time.
    pub fn pass_root(
        &mut self,
        root: &str,
        pacer: &mut Pacer,
        on_changed: &mut dyn FnMut(&std::path::Path),
    ) -> Pass {
        if let Some(held) = self.held(root) {
            return held;
        }
        let pass = self.pass_with(root, pacer, on_changed);
        self.note_big(root, &pass);
        pass
    }

    /// `apply` for a loop that walks many roots: a held big root is not read (its next whole count finds the change),
    /// and a root that has no tree here is read only in the folders the stream named, never whole.
    pub fn apply_root(&mut self, root: &str, dirty: &[String], pacer: &mut Pacer) -> Pass {
        if let Some(held) = self.held(root) {
            return held;
        }
        self.select(root);
        if self.tree.len() == 0 {
            let named: Vec<&str> = dirty
                .iter()
                .map(|d| d.trim_end_matches('/'))
                .filter(|d| Path::new(d).starts_with(root))
                .collect();
            if named.is_empty() {
                return Pass::default();
            }
            return self.pass_events(&named);
        }
        self.apply(root, dirty, pacer)
    }

    /// Bytes the cache holds now.
    pub fn bytes(&self) -> usize {
        self.tree.bytes() + self.shelf.iter().map(Tree::bytes).sum::<usize>()
    }

    pub fn folders(&self) -> usize {
        self.tree.len() + self.shelf.iter().map(Tree::len).sum::<usize>()
    }

    /// Makes `self.tree` the tree of `root` (empty when there is none): the tree held now goes to the shelf, and the
    /// shelved tree of `root` comes out of it.
    fn select(&mut self, root: &str) {
        if self.tree.len() > 0 && self.tree.name(0) == root.as_bytes() {
            return;
        }
        let held = std::mem::take(&mut self.tree);
        if held.len() > 0 {
            self.shelf.push(held);
        }
        if let Some(i) = self.shelf.iter().position(|t| t.name(0) == root.as_bytes()) {
            self.tree = self.shelf.swap_remove(i);
        }
    }

    /// The most folders the tree of the root being read may keep: the cap of one tree, less what the shelf holds, and
    /// never past `SHELF_CAP` folders in all.
    fn room(&self) -> usize {
        let shelved: usize = self.shelf.iter().map(Tree::len).sum();
        self.cap.min(SHELF_CAP.saturating_sub(shelved))
    }

    /// The repeat pass fed by the file event stream: `dirty` holds the folders the stream named. Each one that is still
    /// a folder is opened and named in `changed`; no other folder is read or stat. The cache is not changed, so the
    /// full pass that runs as the fallback (a rescan request, a restart, the slow cadence) still sees the same times.
    pub fn pass_events(&self, dirty: &[&str]) -> Pass {
        let mut out = Pass {
            folders: self.folders(),
            ..Pass::default()
        };
        for d in dirty {
            if fs::symlink_metadata(d).is_ok_and(|m| m.is_dir()) {
                let _ = fs::read_dir(d).map(|rd| rd.flatten().count());
                out.changed.push((*d).to_string());
                out.opened += 1;
            }
        }
        out
    }

    /// One pass over `root` and everything under it (a link is no folder and is not followed). The changed folders are
    /// collected in `Pass::changed`; the first pass names every folder, so a caller that holds a big tree uses
    /// `pass_with` and takes each name as it comes.
    pub fn pass(&mut self, root: &str, pacer: &mut Pacer) -> Pass {
        let mut changed = Vec::new();
        let mut out = self.pass_with(root, pacer, &mut |p| {
            changed.push(p.to_string_lossy().into_owned())
        });
        out.changed = changed;
        out
    }

    /// As `pass`, but each changed folder goes to `on_changed` as it is found and `Pass::changed` stays empty, so a
    /// first pass over a large tree does not hold one path string for each folder.
    pub fn pass_with(
        &mut self,
        root: &str,
        pacer: &mut Pacer,
        on_changed: &mut dyn FnMut(&std::path::Path),
    ) -> Pass {
        let mut out = Pass::default();
        self.select(root);
        let old_root = if self.tree.len() > 0 { Some(0) } else { None };
        // A repeat pass that finds every folder as it was keeps the one tree it has: no second copy is built, so the
        // old and the new tree are never alive together (the common case; a change falls through to the rebuild).
        if old_root.is_some() && unchanged(&self.tree, 0, &mut PathBuf::from(root), pacer) {
            out.folders = self.tree.len();
            return out;
        }
        let cap = self.room();
        let old = std::mem::take(&mut self.tree);
        let mut fresh = Tree::default();
        let mut path = PathBuf::from(root);
        let k = Known {
            old: &old,
            only: None,
        };
        let mut sink = Sink {
            out: &mut out,
            over: false,
            cap,
            streamed: 0,
            on_changed,
        };
        visit(&k, &mut fresh, &mut path, root, old_root, pacer, &mut sink);
        let (over, streamed) = (sink.over, sink.streamed);
        fresh.shrink();
        out.folders = if over { streamed } else { fresh.len() };
        out.over = over;
        self.tree = fresh;
        out
    }

    /// Feeds the walk from the file event stream: re-reads only the folders in `dirty` (and what lies under a new
    /// or changed one), and copies every other known folder as it stands with no `lstat`. A path outside `root` is
    /// ignored. With no known tree for `root` it does one full pass. The stream names the folder whose entries
    /// changed; a rescan request (`MustScanSubDirs`) is the caller's call to `pass`.
    pub fn apply(&mut self, root: &str, dirty: &[String], pacer: &mut Pacer) -> Pass {
        self.select(root);
        if self.tree.len() == 0 {
            return self.pass_with(root, pacer, &mut |_| {});
        }
        // The dirty folders and each folder above them, up to the root: the only folders the walk goes into.
        let mut mark: HashSet<PathBuf> = HashSet::new();
        for d in dirty {
            let mut p = Path::new(d.trim_end_matches('/'));
            if !p.starts_with(root) {
                continue;
            }
            mark.insert(p.to_path_buf());
            while p != Path::new(root) {
                match p.parent() {
                    Some(up) => {
                        p = up;
                        mark.insert(p.to_path_buf());
                    }
                    None => break,
                }
            }
        }
        let cap = self.room();
        let old = std::mem::take(&mut self.tree);
        let mut fresh = Tree::default();
        let mut out = Pass::default();
        let mut path = PathBuf::from(root);
        let k = Known {
            old: &old,
            only: Some(&mark),
        };
        // Only the dirty folders are opened, so the list is as long as the event batch, never the tree.
        let mut changed = Vec::new();
        let mut collect = |p: &std::path::Path| changed.push(p.to_string_lossy().into_owned());
        let mut sink = Sink {
            out: &mut out,
            over: false,
            cap,
            streamed: 0,
            on_changed: &mut collect,
        };
        visit(&k, &mut fresh, &mut path, root, Some(0), pacer, &mut sink);
        let (over, streamed) = (sink.over, sink.streamed);
        out.changed = changed;
        fresh.shrink();
        out.folders = if over { streamed } else { fresh.len() };
        self.tree = fresh;
        out
    }
}

/// True when folder `i` and every known folder under it still has the time the tree holds. Reads, never writes.
fn unchanged(t: &Tree, i: usize, path: &mut PathBuf, pacer: &mut Pacer) -> bool {
    pacer.before_folder();
    let Ok(meta) = fs::symlink_metadata(&*path) else {
        return false;
    };
    if !meta.is_dir() || mtime_ns(&meta) != t.mtime.get(i) {
        return false;
    }
    let mut j = i + 1;
    while j < t.end.get(i) as usize {
        path.push(String::from_utf8_lossy(t.name(j)).as_ref());
        let ok = unchanged(t, j, path, pacer);
        path.pop();
        if !ok {
            return false;
        }
        j = t.end.get(j) as usize;
    }
    true
}

/// Copies the known subtree at `o` into `fresh` as it stands, with no system call.
fn copy_subtree(old: &Tree, fresh: &mut Tree, o: usize) {
    let base = fresh.len();
    let end = old.end.get(o) as usize;
    for i in o..end {
        let me = fresh.push(&String::from_utf8_lossy(old.name(i)), old.mtime.get(i));
        fresh
            .end
            .set(me, (base + old.end.get(i) as usize - o) as u32);
    }
}

fn epoch_s() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The most folders one tree keeps. A walk over a bigger tree lets the tree go and only counts the rest of its folders:
/// the counts are all the loop reads from a pass, and 967,000 folders of names held about 12 MB, over the 5 MB bar.
const TREE_CAP: usize = 32_768;
/// The most folders all the trees together keep (about 1.5 MB at the 12 bytes a folder measured above).
const SHELF_CAP: usize = 131_072;
/// How long a root past the cap goes uncounted by the loop (a week). The count is a figure of the `walk` line only, and
/// one whole count of a million folders costs minutes of CPU, so it is taken rarely and kept across a restart.
const BIG_REPEAT: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Counts the folders under `path` (and `path` itself) with no tree: each one is named to the sink as changed.
fn count_visit(path: &mut PathBuf, pacer: &mut Pacer, sink: &mut Sink) {
    pacer.before_folder();
    let Ok(meta) = fs::symlink_metadata(&*path) else {
        return;
    };
    if !meta.is_dir() {
        return;
    }
    sink.streamed += 1;
    (sink.on_changed)(path);
    sink.out.changed_count += 1;
    sink.out.opened += 1;
    let names = crate::sys::list_subfolders_packed(path).unwrap_or_default();
    for i in 0..names.len() {
        path.push(names.get(i));
        count_visit(path, pacer, sink);
        path.pop();
    }
}

/// What `visit` reads: the known tree, and the folders to go into (all of them when `only` is `None`).
struct Known<'a> {
    old: &'a Tree,
    only: Option<&'a HashSet<PathBuf>>,
}

/// Where a pass reports: its counts, and the callback each changed folder goes to.
struct Sink<'a> {
    out: &'a mut Pass,
    /// Set once the tree grew past `TREE_CAP`: the rest of the pass only counts, and no tree is kept.
    over: bool,
    /// The most folders the tree keeps.
    cap: usize,
    /// Folders counted after the tree was let go.
    streamed: usize,
    on_changed: &'a mut dyn FnMut(&std::path::Path),
}

fn visit(
    k: &Known,
    fresh: &mut Tree,
    path: &mut PathBuf,
    name: &str,
    old_idx: Option<usize>,
    pacer: &mut Pacer,
    sink: &mut Sink,
) {
    let (old, only) = (k.old, k.only);
    if let (Some(mark), Some(o)) = (only, old_idx) {
        if !mark.contains(&*path) {
            copy_subtree(old, fresh, o);
            return;
        }
    }
    pacer.before_folder();
    let Ok(meta) = fs::symlink_metadata(&*path) else {
        return;
    };
    if !meta.is_dir() {
        return;
    }
    if sink.over || fresh.len() >= sink.cap {
        if !sink.over {
            sink.over = true;
            *fresh = Tree::default();
            sink.streamed = sink.cap;
        }
        count_visit(path, pacer, sink);
        return;
    }
    let mt = mtime_ns(&meta);
    let me = fresh.push(name, mt);
    let same = old_idx.is_some_and(|o| old.mtime.get(o) == mt);
    if same {
        // Nothing was added, removed or renamed here: the known children stand, and each is looked at.
        let o = old_idx.unwrap_or(0);
        for c in old.children(o) {
            let child = String::from_utf8_lossy(old.name(c)).into_owned();
            path.push(&child);
            visit(k, fresh, path, &child, Some(c), pacer, sink);
            path.pop();
        }
    } else {
        (sink.on_changed)(path);
        sink.out.changed_count += 1;
        sink.out.opened += 1;
        let mut names = crate::sys::list_subfolders_packed(path).unwrap_or_default();
        names.sort();
        let kids: Vec<usize> = old_idx.map(|o| old.children(o)).unwrap_or_default();
        for n in names.sorted() {
            let known = kids
                .binary_search_by(|&k| old.name(k).cmp(n.as_bytes()))
                .ok()
                .map(|p| kids[p]);
            path.push(n);
            visit(k, fresh, path, n, known, pacer, sink);
            path.pop();
        }
    }
    if !sink.over {
        fresh.end.set(me, fresh.len() as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_found_across_samples_blocks_and_long_names() {
        let mut t = Tree::default();
        let long = "x".repeat(600);
        let mut want = Vec::new();
        for i in 0..5000usize {
            let n = if i % 997 == 0 {
                long.clone()
            } else {
                // 40 to 250 bytes, so the names fill several blocks and some are moved to the next block.
                format!("{i}-{}", "n".repeat(40 + i % 210))
            };
            t.push(&n, i as u32);
            want.push(n);
        }
        for (i, n) in want.iter().enumerate() {
            assert_eq!(t.name(i), n.as_bytes(), "name {i}");
        }
    }

    #[test]
    fn a_subtree_end_is_kept_in_one_byte_or_in_the_side_list() {
        let mut e = Ends::default();
        for _ in 0..1000 {
            e.push();
        }
        e.set(5, 6);
        e.set(7, 7 + 254);
        e.set(9, 9 + 255);
        e.set(2, 1000);
        e.shrink();
        assert_eq!(
            (e.get(5), e.get(7), e.get(9), e.get(2)),
            (6, 261, 264, 1000)
        );
    }

    fn no_rest(p: &mut Pacer) {
        p.slice_ms = u64::MAX;
    }

    #[test]
    fn a_repeat_pass_with_no_change_builds_no_second_tree() {
        let root = std::env::temp_dir().join(format!("sj-keep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["a/x", "b"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let r = root.to_str().unwrap().to_string();
        let (mut hot, mut rest) = (|| false, || ());
        let mut w = Walker::new();
        let mut pacer = Pacer::new(&mut hot, &mut rest);
        no_rest(&mut pacer);
        assert_eq!(w.pass(&r, &mut pacer).folders, 4);
        let before = w.tree.mtime.blocks[0].as_ptr();
        let again = w.pass(&r, &mut pacer);
        assert_eq!(
            (again.folders, again.changed_count, again.opened),
            (4, 0, 0)
        );
        assert_eq!(w.tree.mtime.blocks[0].as_ptr(), before);
        // A change is still found, by the rebuild.
        fs::create_dir(root.join("a/x/new")).unwrap();
        let got = w.pass(&r, &mut pacer);
        assert_eq!(got.folders, 5);
        assert_eq!(
            got.changed,
            vec![format!("{r}/a/x"), format!("{r}/a/x/new")]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_walk_over_many_roots_repeats_each_root_with_no_folder_opened() {
        let base = std::env::temp_dir().join(format!("sj-roots-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let roots: Vec<String> = ["one", "two", "three"]
            .iter()
            .map(|n| {
                fs::create_dir_all(base.join(n).join("a/x")).unwrap();
                base.join(n).to_str().unwrap().to_string()
            })
            .collect();
        let (mut hot, mut rest) = (|| false, || ());
        let mut w = Walker::new();
        let mut pacer = Pacer::new(&mut hot, &mut rest);
        no_rest(&mut pacer);
        let sweep = |w: &mut Walker, pacer: &mut Pacer| {
            roots.iter().fold((0, 0), |(o, f), r| {
                let p = w.pass_root(r, pacer, &mut |_| {});
                (o + p.opened, f + p.folders)
            })
        };
        assert_eq!(sweep(&mut w, &mut pacer), (9, 9));
        // The second sweep over the same roots reads no folder: each root repeats from its own tree.
        assert_eq!(sweep(&mut w, &mut pacer), (0, 9));
        assert_eq!(w.folders(), 9);
        // A change in one root opens only that root's changed folder and the new one under it.
        fs::create_dir(base.join("two/a/x/new")).unwrap();
        let (opened, folders) = sweep(&mut w, &mut pacer);
        assert_eq!((opened, folders), (2, 10));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_tree_costs_six_bytes_a_folder_and_a_rebuild_never_grows_its_columns() {
        let root = std::env::temp_dir().join(format!("sj-bytes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for i in 0..40 {
            fs::create_dir_all(root.join(format!("d{i:02}/x"))).unwrap();
        }
        let r = root.to_str().unwrap().to_string();
        let (mut hot, mut rest) = (|| false, || ());
        let mut w = Walker::new();
        let mut pacer = Pacer::new(&mut hot, &mut rest);
        no_rest(&mut pacer);
        let n = w.pass(&r, &mut pacer).folders;
        // A byte each for the name's length and the subtree's size, 4 for the folded time, 4 for each 16th folder's
        // name start, and the names: nothing wider.
        let cost = |n: usize| n * 6 + n.div_ceil(SAMPLE) * 4;
        let names = |t: &Tree| t.names.iter().map(|b| b.len()).sum::<usize>();
        assert_eq!(w.tree.bytes(), cost(n) + names(&w.tree));
        // A rebuild holds no slack either: the columns grow in blocks, never by doubling.
        fs::create_dir(root.join("d00/x/new")).unwrap();
        let again = w.pass(&r, &mut pacer);
        assert_eq!(again.folders, n + 1);
        assert_eq!(w.tree.bytes(), cost(n + 1) + names(&w.tree));
        // A change of a folder's time is still seen, through the folded time.
        fs::create_dir(root.join("d01/x/new")).unwrap();
        assert_eq!(w.pass(&r, &mut pacer).changed_count, 2);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_walk_over_a_tree_past_the_cap_counts_every_folder_and_keeps_no_tree() {
        let root = std::env::temp_dir().join(format!("sj-cap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for i in 0..10 {
            fs::create_dir_all(root.join(format!("d{i}/x/y"))).unwrap();
        }
        let r = root.to_str().unwrap().to_string();
        let (mut hot, mut rest) = (|| false, || ());
        let mut pacer = Pacer::new(&mut hot, &mut rest);
        no_rest(&mut pacer);
        let whole = Walker::new().pass(&r, &mut pacer);
        assert_eq!(whole.folders, 31);
        let mut w = Walker::with_cap(8);
        let mut named = 0;
        let capped = w.pass_with(&r, &mut pacer, &mut |_| named += 1);
        assert_eq!(capped.folders, 31);
        assert_eq!((capped.changed_count, capped.opened), (31, 31));
        assert_eq!(named, 31);
        assert_eq!(w.bytes(), 0, "no tree is kept");
        // The next pass counts the same again, and a small tree under the cap is kept as before.
        assert_eq!(w.pass_with(&r, &mut pacer, &mut |_| ()).folders, 31);
        let mut small = Walker::with_cap(64);
        assert_eq!(small.pass(&r, &mut pacer).folders, 31);
        assert!(small.bytes() > 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_big_root_is_counted_once_and_a_root_with_no_tree_is_read_only_where_named() {
        let base = std::env::temp_dir().join(format!("sj-big-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        for i in 0..10 {
            fs::create_dir_all(base.join(format!("big/d{i}/x/y"))).unwrap();
        }
        fs::create_dir_all(base.join("small/a")).unwrap();
        let (big, small) = (
            base.join("big").to_str().unwrap().to_string(),
            base.join("small").to_str().unwrap().to_string(),
        );
        let (mut hot, mut rest) = (|| false, || ());
        let mut pacer = Pacer::new(&mut hot, &mut rest);
        no_rest(&mut pacer);
        let mut w = Walker::with_cap(8);
        w.big_repeat = Duration::from_secs(3600);
        let first = w.pass_root(&big, &mut pacer, &mut |_| ());
        assert!(first.over && first.folders == 31 && first.opened == 31);
        // The big root is held: its count comes back and nothing is read; a new folder in it is not seen yet.
        fs::create_dir(base.join("big/d0/new")).unwrap();
        let held = w.pass_root(&big, &mut pacer, &mut |_| ());
        assert_eq!((held.folders, held.opened, held.over), (31, 0, true));
        let dirty = vec![format!("{big}/d0")];
        assert_eq!(w.apply_root(&big, &dirty, &mut pacer).opened, 0);
        // The small root has no tree: the stream's folders are opened and no more; nothing named reads nothing.
        assert_eq!(w.pass_root(&small, &mut pacer, &mut |_| ()).folders, 2);
        let other = vec![format!("{big}/d1")];
        assert_eq!(w.apply_root(&small, &other, &mut pacer).opened, 0);
        // A held root is read again once its wait is over.
        let mut quick = Walker::with_big_repeat(Duration::ZERO);
        quick.cap = 8;
        assert_eq!(quick.pass_root(&big, &mut pacer, &mut |_| ()).folders, 32);
        assert_eq!(quick.pass_root(&big, &mut pacer, &mut |_| ()).opened, 32);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_big_root_counted_before_a_restart_is_not_read_again() {
        let base = std::env::temp_dir().join(format!("sj-bigstate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        for i in 0..10 {
            fs::create_dir_all(base.join(format!("big/d{i}/x/y"))).unwrap();
        }
        let big = base.join("big").to_str().unwrap().to_string();
        let state = base.join(crate::bigroots::BIG_FILE);
        let (mut hot, mut rest) = (|| false, || ());
        let mut pacer = Pacer::new(&mut hot, &mut rest);
        no_rest(&mut pacer);
        let mut first = Walker::with_state(state.clone());
        first.cap = 8;
        let counted = first.pass_root(&big, &mut pacer, &mut |_| ());
        assert!(counted.over && counted.opened == 31);
        // A new start reads the count from the file and opens no folder of the root.
        let mut second = Walker::with_state(state.clone());
        second.cap = 8;
        let held = second.pass_root(&big, &mut pacer, &mut |_| ());
        assert_eq!((held.folders, held.opened, held.over), (31, 0, true));
        // A count older than the wait is read again.
        let old = vec![(big.clone(), 31, epoch_s() - BIG_REPEAT.as_secs() - 5)];
        crate::bigroots::store(&state, &old).unwrap();
        let mut third = Walker::with_state(state);
        third.cap = 8;
        assert_eq!(third.pass_root(&big, &mut pacer, &mut |_| ()).opened, 31);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn apply_reads_only_the_dirty_folders() {
        let root = std::env::temp_dir().join(format!("sj-apply-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["a/x", "a/y", "b/z"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let r = root.to_str().unwrap().to_string();
        let (mut hot, mut rest) = (|| false, || ());
        let mut w = Walker::new();
        let mut pacer = Pacer::new(&mut hot, &mut rest);
        no_rest(&mut pacer);
        assert_eq!(w.pass(&r, &mut pacer).folders, 6);
        // A new folder under a, and a change in b that the event stream names; a folder it does not name stays.
        fs::create_dir(root.join("a/new")).unwrap();
        let dirty = vec![format!("{r}/a"), "/elsewhere".to_string()];
        let got = w.apply(&r, &dirty, &mut pacer);
        assert_eq!(got.folders, 7);
        assert_eq!(got.opened, 2);
        assert_eq!(got.changed, vec![format!("{r}/a"), format!("{r}/a/new")]);
        // A change the stream did not name is not seen by apply, and is seen by the next full pass.
        fs::create_dir(root.join("b/late")).unwrap();
        assert_eq!(w.apply(&r, &[], &mut pacer).folders, 7);
        assert_eq!(w.pass(&r, &mut pacer).folders, 8);
        let _ = fs::remove_dir_all(&root);
    }
}
