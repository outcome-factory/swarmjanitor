//! Port of the finding half of `src/worktrees-find.mjs` and of `src/walk.mjs`: which folders hold a git repository,
//! which hold none (a possible plain copy), and which folders of the scratch root group sessions. Finding only: the
//! judge decides. An unreadable folder has no entries and is skipped, as in Node.

use crate::packed::Packed;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

/// The folders known as a git checkout or as inside one, kept as 64-bit hashes of their paths: a home with thousands
/// of worktrees held a path for each, and that list was the largest part of the finder's memory. Two paths with one
/// hash (about 1 in 10^10 for this many) make a folder look like part of a checkout, which keeps it: the safe side.
#[derive(Default)]
pub struct Checkouts(HashSet<u64>);

fn path_hash(p: &Path) -> u64 {
    let mut h = DefaultHasher::new();
    p.hash(&mut h);
    h.finish()
}

impl Checkouts {
    fn insert(&mut self, p: &Path) {
        self.0.insert(path_hash(p));
    }

    fn contains(&self, p: &Path) -> bool {
        self.0.contains(&path_hash(p))
    }
}

/// Where `find_code_repos` looked and what it found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CodeRepos {
    /// Folders with a `.git` directory (never a worktree's `.git` file).
    pub found: Vec<String>,
    /// Folders with no `.git` that sit inside no checkout: each a possible plain copy.
    pub plain: Vec<String>,
    /// A root that is missing, a link or no folder, named with the reason.
    pub refused: Vec<String>,
}

/// What changes when a folder changes, as the print of a repository in the Node engine's `cache.json` is written
/// (`folderPrint` of `src/rules.mjs`): `mtimeMs:ctimeMs:ino`, the times in milliseconds as a number with a fraction.
/// `None` when it cannot be read or is no folder (never cached). The order differs from `folderPrint` of
/// `src/act.mjs` (`ino:mtimeMs:ctimeMs`, `lookread::folder_print`), which keys the act check and not the cache.
pub fn folder_print(path: &str) -> Option<String> {
    crate::lookread::folder_print(path)
}

/// Git repositories up to two levels under each root, and the folders there that hold no `.git` and are inside no
/// checkout. A name that starts with a dot and `node_modules` are skipped.
pub fn find_code_repos(roots: &[String]) -> CodeRepos {
    let mut res = CodeRepos::default();
    let mut found = Vec::new();
    let mut plain = Vec::new();
    for_each_root(roots, &mut res.refused, &mut |root, checkouts| {
        let mut on_found = |p: &Path| found.push(p.to_string_lossy().into_owned());
        let mut on_plain = |p: &Path| plain.push(p.to_string_lossy().into_owned());
        walk(
            Path::new(root),
            1,
            checkouts,
            &mut on_found,
            &mut Some(&mut on_plain),
        );
    });
    res.found = found;
    res.plain = plain;
    res
}

/// The folders `find_code_repos` names as `plain`, alone: the repositories are not listed, so a caller that holds them
/// another way (`find_found`) does not hold them twice.
pub fn find_plain(roots: &[String]) -> Vec<String> {
    let mut refused = Vec::new();
    let mut plain = Vec::new();
    for_each_root(roots, &mut refused, &mut |root, checkouts| {
        let mut on_plain = |p: &Path| plain.push(p.to_string_lossy().into_owned());
        walk(
            Path::new(root),
            1,
            checkouts,
            &mut |_| {},
            &mut Some(&mut on_plain),
        );
    });
    plain
}

/// The repositories `find_code_repos` found, kept for a caller that only asks about them: for each root one packed,
/// sorted list of the paths under it with the root's own text left off, so no path is held as a `String` and the root
/// is held once.
#[derive(Debug, Default)]
pub struct Found {
    roots: Vec<(String, Packed)>,
}

impl Found {
    /// The list `find_found` gave, rebuilt from its paths.
    pub fn from_paths(roots: &[String], paths: &[String]) -> Found {
        let mut out = Found::default();
        for root in roots {
            let pre = root.trim_end_matches('/').to_string();
            let mut list = Packed::default();
            for path in paths {
                if let Some(rest) = path
                    .strip_prefix(pre.as_str())
                    .and_then(|r| r.strip_prefix('/'))
                {
                    list.push(rest);
                }
            }
            list.sort();
            out.roots.push((pre, list));
        }
        out
    }

    /// Adds paths to the lists of the roots they lie under, and keeps the lists sorted.
    pub fn add(&mut self, paths: &[String]) {
        for (pre, list) in &mut self.roots {
            for path in paths {
                if let Some(rest) = path
                    .strip_prefix(pre.as_str())
                    .and_then(|r| r.strip_prefix('/'))
                {
                    list.push(rest);
                }
            }
            list.sort();
        }
    }

    /// A list with a place for each root, filled one path at a time with `push` and sorted by `finish`: no vector of
    /// the paths is held.
    pub fn builder(roots: &[String]) -> Found {
        Found {
            roots: roots
                .iter()
                .map(|r| (r.trim_end_matches('/').to_string(), Packed::default()))
                .collect(),
        }
    }

    /// Adds one path to the list of each root it lies under (see `builder`).
    pub fn push(&mut self, path: &str) {
        for (pre, list) in &mut self.roots {
            if let Some(rest) = path
                .strip_prefix(pre.as_str())
                .and_then(|r| r.strip_prefix('/'))
            {
                list.push(rest);
            }
        }
    }

    /// Sorts the lists the builder filled.
    pub fn finish(mut self) -> Found {
        for (_, list) in &mut self.roots {
            list.sort();
        }
        self
    }

    pub fn len(&self) -> usize {
        self.roots.iter().map(|(_, p)| p.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.roots.iter().all(|(_, p)| p.is_empty())
    }

    /// Number of `path` in this list (the lists of the roots follow one another), if it was found.
    pub fn find(&self, path: &str) -> Option<usize> {
        let mut base = 0;
        for (root, list) in &self.roots {
            let rest = path
                .strip_prefix(root.as_str())
                .and_then(|r| r.strip_prefix('/'));
            if let Some(i) = rest.and_then(|r| list.find(r)) {
                return Some(base + i);
            }
            base += list.len();
        }
        None
    }

    /// The path number `i`, joined back to its root.
    pub fn get(&self, mut i: usize) -> String {
        for (root, list) in &self.roots {
            if i < list.len() {
                return format!("{root}/{}", list.get(i));
            }
            i -= list.len();
        }
        String::new()
    }
}

/// The repositories `find_code_repos` names as `found`, as a `Found`: no folder list is built for a folder read.
pub fn find_found(roots: &[String]) -> Found {
    let mut out = Found::default();
    let mut refused = Vec::new();
    for_each_root(roots, &mut refused, &mut |root, checkouts| {
        let pre = root.trim_end_matches('/').to_string();
        let mut list = Packed::default();
        let mut on_found = |p: &Path| {
            let full = p.to_string_lossy();
            // Every path here is the root joined with a name, so the root's text and a slash always lead it.
            if let Some(rest) = full
                .strip_prefix(pre.as_str())
                .and_then(|r| r.strip_prefix('/'))
            {
                list.push(rest);
            }
        };
        walk(Path::new(root), 1, checkouts, &mut on_found, &mut None);
        list.sort();
        out.roots.push((pre, list));
    });
    out
}

/// As `find_found`, each repository handed to `f` as its path, one at a time: no list of them is held.
pub fn each_found(roots: &[String], f: &mut dyn FnMut(&str)) {
    let mut refused = Vec::new();
    for_each_root(roots, &mut refused, &mut |root, checkouts| {
        walk(
            Path::new(root),
            1,
            checkouts,
            &mut |p: &Path| f(&p.to_string_lossy()),
            &mut None,
        );
    });
}

fn for_each_root(
    roots: &[String],
    refused: &mut Vec<String>,
    each: &mut dyn FnMut(&str, &mut Checkouts),
) {
    let mut checkouts = Checkouts::default();
    for root in roots {
        match fs::symlink_metadata(root) {
            Err(_) => refused.push(format!("{root} (missing)")),
            Ok(m) if m.file_type().is_symlink() => refused.push(format!("{root} (a link)")),
            Ok(m) if !m.is_dir() => refused.push(format!("{root} (not a folder)")),
            Ok(_) => each(root, &mut checkouts),
        }
    }
}

/// Goes through the folders under `dir` one entry at a time (no list of them is built): each folder with a `.git`
/// directory goes to `on_found`, and, when `plain` is given, each plain copy is added to it.
fn walk(
    dir: &Path,
    depth: u32,
    checkouts: &mut Checkouts,
    on_found: &mut dyn FnMut(&Path),
    plain: &mut Option<&mut dyn FnMut(&Path)>,
) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for ent in rd.flatten() {
        if !ent.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let name = ent.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let path = ent.path();
        let dot_git = fs::symlink_metadata(path.join(".git")).ok();
        if dot_git.as_ref().is_some_and(|m| m.is_dir()) {
            on_found(&path);
            continue;
        }
        if dot_git.is_some() {
            checkouts.insert(&path);
        }
        if path.parent().is_some_and(|p| checkouts.contains(p)) {
            checkouts.insert(&path);
        } else if dot_git.is_none() {
            if let Some(p) = plain.as_mut() {
                p(&path);
            }
        }
        if depth < 2 {
            walk(&path, depth + 1, checkouts, on_found, plain);
        }
    }
}

/// The linked worktrees of the repositories, as `linkedCopies` lists them: each folder named by a `gitdir` file in a
/// repository's `.git/worktrees/*`, never the repository's own checkout, each once, and only a folder that still
/// exists. Read from those files, so no git program runs. Sorted by repository, then by the worktree's name.
pub fn linked_worktrees(repos: impl IntoIterator<Item = impl AsRef<str>>) -> Vec<String> {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut out = Vec::new();
    for repo in repos {
        let repo = repo.as_ref();
        let main = fs::canonicalize(repo).ok();
        let Ok(rd) = fs::read_dir(Path::new(repo).join(".git").join("worktrees")) else {
            continue;
        };
        let mut names: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        names.sort();
        for dir in names {
            let Ok(text) = fs::read_to_string(dir.join("gitdir")) else {
                continue;
            };
            let Some(wt) = text.trim_end().strip_suffix("/.git") else {
                continue;
            };
            let Ok(real) = fs::canonicalize(wt) else {
                continue;
            };
            if Some(&real) == main.as_ref() || !seen.insert(real) {
                continue;
            }
            out.push(wt.to_string());
        }
    }
    out
}

/// The `repoRoots` mark as a list: `None` for "" (use the known repositories' parent folders), an empty list for
/// "none", else the absolute paths named.
pub fn roots_of(mark: &str) -> Option<Vec<String>> {
    let m = mark.trim();
    if m.is_empty() {
        None
    } else if m == "none" {
        Some(Vec::new())
    } else {
        Some(
            m.split(':')
                .filter(|p| p.starts_with('/'))
                .map(String::from)
                .collect(),
        )
    }
}

/// A scratch folder name that groups sessions: `-...`, `X--...` (one letter) or `s`.
pub fn is_scratch_group(name: &str) -> bool {
    let b = name.as_bytes();
    name == "s"
        || b.first() == Some(&b'-')
        || (b.len() >= 3 && b[0].is_ascii_alphabetic() && &b[1..3] == b"--")
}

/// Every session scratch folder under `root`: the folders and links inside each group folder.
pub fn scratch_candidates(root: &str) -> Vec<String> {
    let mut out = Vec::new();
    scratch_each(root, &mut |p| out.push(p));
    out
}

/// As `scratch_candidates`, naming each folder to `f` as it is read, so none is held.
pub fn scratch_each(root: &str, f: &mut dyn FnMut(String)) {
    let Ok(real) = fs::canonicalize(root) else {
        return;
    };
    let Ok(top) = fs::read_dir(&real) else {
        return;
    };
    for t in top.flatten() {
        let Some(name) = t.file_name().to_str().map(String::from) else {
            continue;
        };
        if !t.file_type().is_ok_and(|ft| ft.is_dir()) || !is_scratch_group(&name) {
            continue;
        }
        let Ok(inner) = fs::read_dir(t.path()) else {
            continue;
        };
        for e in inner.flatten() {
            if e.file_type().is_ok_and(|ft| ft.is_dir() || ft.is_symlink()) {
                f(e.path().to_string_lossy().into_owned());
            }
        }
    }
}

/// The top-level names of a known repository's remote default branch, or `None` when it has none or cannot be read.
/// The caller supplies it: reading the names takes a git program, which this finder does not start (`gitcli.rs` does).
pub type TopNames<'a> = dyn FnMut(&str) -> Option<Vec<String>> + 'a;

/// The first known repository whose remote default branch has every one of its top-level names in `names`.
pub fn copy_of(names: &HashSet<String>, repos: &[String], top: &mut TopNames) -> Option<String> {
    repos
        .iter()
        .find(|r| top(r).is_some_and(|t| !t.is_empty() && t.iter().all(|n| names.contains(n))))
        .cloned()
}

/// The top-level names of repositories, each read once: asking for many folders reads no repository twice. Each
/// repository's names are held as sorted 64-bit hashes in the place of the repository in the list, so 20,000
/// repositories hold about 2 MB, not the names as text. The repositories read so far are indexed by their smallest
/// name's hash, so a folder is matched by looking up its own names, not by looking at every repository.
#[derive(Default)]
pub struct Tops {
    held: Vec<Option<Box<[u64]>>>,
    /// The smallest top-level name hash of a repository read so far, with the positions of the repositories that have it.
    by_name: std::collections::HashMap<u64, Vec<u32>>,
}

impl Tops {
    /// As `copy_of`.
    pub fn copy_of(
        &mut self,
        names: &HashSet<String>,
        repos: &[String],
        top: &mut TopNames,
    ) -> Option<String> {
        self.copy_of_at(names, repos.len(), &|i| repos[i].clone(), top)
    }

    /// As `copy_of`, with the repositories given as a count and a reader of each one's path.
    pub fn copy_of_at(
        &mut self,
        names: &HashSet<String>,
        count: usize,
        repo: &dyn Fn(usize) -> String,
        top: &mut TopNames,
    ) -> Option<String> {
        if count < self.held.len() {
            *self = Tops::default();
        }
        let mut have: Vec<u64> = names.iter().map(|n| name_hash(n)).collect();
        have.sort_unstable();
        let fits = |t: &Option<Box<[u64]>>| {
            t.as_ref()
                .is_some_and(|t| !t.is_empty() && t.iter().all(|h| have.binary_search(h).is_ok()))
        };
        // The first repository already read that fits: its smallest name is one of the folder's.
        let best = have
            .iter()
            .filter_map(|h| self.by_name.get(h))
            .flatten()
            .copied()
            .filter(|&i| fits(&self.held[i as usize]))
            .min();
        if let Some(i) = best {
            return Some(repo(i as usize));
        }
        // Then the repositories not read yet, in order, until one fits.
        for i in self.held.len()..count {
            let read = top(&repo(i)).filter(|t| !t.is_empty()).map(|t| {
                let mut h: Vec<u64> = t.iter().map(|n| name_hash(n)).collect();
                h.sort_unstable();
                h.into_boxed_slice()
            });
            if let Some(least) = read.as_ref().and_then(|t| t.first()) {
                self.by_name.entry(*least).or_default().push(i as u32);
            }
            self.held.push(read);
            if fits(&self.held[i]) {
                return Some(repo(i));
            }
        }
        None
    }
}

/// Every folder of `plain` that is no known repository and copies one (a folder that cannot be read is skipped),
/// as the real path of the folder.
pub fn plain_copies(plain: &[String], known: &[String], top: &mut TopNames) -> Vec<String> {
    plain_copies_of(plain, known, top)
        .into_iter()
        .map(|(copy, _)| copy)
        .collect()
}

/// As `plain_copies`, with the known repository each copy matches beside it: (the copy's real path, the repository).
/// The plain-copy judge asks that repository's git about the copy.
pub fn plain_copies_of(
    plain: &[String],
    known: &[String],
    top: &mut TopNames,
) -> Vec<(String, String)> {
    let known_real: HashSet<PathBuf> = known
        .iter()
        .filter_map(|k| fs::canonicalize(k).ok())
        .collect();
    let mut out = Vec::new();
    for dir in plain {
        let Ok(real) = fs::canonicalize(dir) else {
            continue;
        };
        if known_real.contains(&real) {
            continue;
        }
        let Ok(rd) = fs::read_dir(&real) else {
            continue;
        };
        let names: HashSet<String> = rd
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(String::from))
            .collect();
        if let Some(repo) = copy_of(&names, known, top) {
            out.push((real.to_string_lossy().into_owned(), repo));
        }
    }
    out
}

/// The names a group of copies holds, as hashes, before the group is matched: a copy's names are held as sorted 64-bit
/// hashes (8 bytes each, not a string and a table slot), and a group ends when it holds this many.
const GROUP_NAMES: usize = 2048;

/// A group also ends at this many copies, so a home folder of many small folders never holds more than this many paths.
const GROUP_COPIES: usize = 512;

pub fn name_hash(n: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(n, &mut h);
    std::hash::Hasher::finish(&h)
}

/// As `plain_copies_of`, with the known repositories held as a `Found`. A folder is no copy when it holds a `.git`
/// folder itself (it is a known repository, reached through a link), so no set of the repositories' real paths is built.
/// The copies go in groups: each repository is asked once for a group, not once for each copy, and a copy takes the
/// first repository, in the order of `known`, whose top-level names it holds. A copy's names are compared by 64-bit
/// hash: a clash could only name a folder that the judge of a plain copy then asks git about.
pub fn plain_copies_in(
    plain: &[String],
    known: &Found,
    top: &mut TopNames,
) -> Vec<(String, String)> {
    let mut groups = Groups::default();
    let mut out = Vec::new();
    let mut sink = |c: String, r: String| out.push((c, r));
    for dir in plain {
        groups.add(dir, known, top, &mut sink);
    }
    groups.end(known, top, &mut sink);
    out
}

/// The plain copies under the roots, found as the folders are walked: no list of the plain folders is made (a home
/// folder holds a hundred thousand of them), each one is read as it is met and only one group of copies is held.
pub fn plain_copies_walked(
    roots: &[String],
    known: &Found,
    top: &mut TopNames,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    plain_copies_each(roots, known, top, &mut |c, r| out.push((c, r)));
    out
}

/// As `plain_copies_walked`, but each copy with its repository goes to `sink` as its group is matched: no list is made.
pub fn plain_copies_each(
    roots: &[String],
    known: &Found,
    top: &mut TopNames,
    sink: &mut dyn FnMut(String, String),
) {
    let groups = std::cell::RefCell::new(Groups::default());
    let top = std::cell::RefCell::new(top);
    let sink = std::cell::RefCell::new(sink);
    let mut refused = Vec::new();
    for_each_root(roots, &mut refused, &mut |root, checkouts| {
        let mut on_plain = |p: &Path| {
            if let Some(dir) = p.to_str() {
                groups.borrow_mut().add(
                    dir,
                    known,
                    &mut **top.borrow_mut(),
                    &mut **sink.borrow_mut(),
                );
            }
        };
        walk(
            Path::new(root),
            1,
            checkouts,
            &mut |_| {},
            &mut Some(&mut on_plain),
        );
    });
    let groups = groups.into_inner();
    let top = top.into_inner();
    groups.end(known, top, &mut **sink.borrow_mut());
}

/// The top-level names of each repository asked so far, as hashes: one run of hashes for all of them and a place in it for
/// each repository, not a separate vector for each (a home folder holds thousands of repositories, and a walk asks each).
#[derive(Default)]
struct TopsMemo {
    /// For each repository, where its names start and how many there are (none is a length of 0); `u32::MAX` is not asked.
    slots: Vec<(u32, u32)>,
    names: Vec<u64>,
}

impl TopsMemo {
    /// The names of repository `i` of `total`: asked with `ask` the first time, and read back after that.
    fn get_or_ask(
        &mut self,
        i: usize,
        total: usize,
        ask: impl FnOnce() -> Option<Vec<u64>>,
    ) -> Option<&[u64]> {
        if self.slots.len() < total {
            self.slots.resize(total, (u32::MAX, 0));
        }
        if self.slots[i].0 == u32::MAX {
            let got = ask().unwrap_or_default();
            self.slots[i] = (self.names.len() as u32, got.len() as u32);
            self.names.extend(got);
        }
        let (at, len) = self.slots[i];
        (len > 0).then(|| &self.names[at as usize..(at + len) as usize])
    }
}

/// The copies read so far and not yet matched, and the copies matched.
#[derive(Default)]
struct Groups {
    copies: Vec<(String, Vec<u64>)>,
    held: usize,
    /// The names of each repository asked so far in this walk, as hashes (a repository with none is `None`): a walk
    /// of many groups asks each repository once, not once for each group, so its files are read once.
    tops: TopsMemo,
}

impl Groups {
    fn add(
        &mut self,
        dir: &str,
        known: &Found,
        top: &mut TopNames,
        sink: &mut dyn FnMut(String, String),
    ) {
        'read: {
            let Ok(real) = fs::canonicalize(dir) else {
                break 'read;
            };
            if fs::symlink_metadata(real.join(".git")).is_ok_and(|m| m.is_dir()) {
                break 'read;
            }
            let Ok(rd) = fs::read_dir(&real) else {
                break 'read;
            };
            let mut names: Vec<u64> = rd
                .flatten()
                .filter_map(|e| e.file_name().to_str().map(name_hash))
                .collect();
            // A folder with no names holds none of a repository's top-level names, so no group needs it.
            if names.is_empty() {
                break 'read;
            }
            names.sort_unstable();
            self.held += names.len();
            self.copies
                .push((real.to_string_lossy().into_owned(), names));
        }
        if self.held >= GROUP_NAMES || self.copies.len() >= GROUP_COPIES {
            self.flush(known, top, sink);
        }
    }

    fn flush(&mut self, known: &Found, top: &mut TopNames, sink: &mut dyn FnMut(String, String)) {
        copy_group(
            std::mem::take(&mut self.copies),
            known,
            top,
            sink,
            &mut self.tops,
        );
        self.held = 0;
    }

    fn end(mut self, known: &Found, top: &mut TopNames, sink: &mut dyn FnMut(String, String)) {
        self.flush(known, top, sink);
    }
}

fn copy_group(
    copies: Vec<(String, Vec<u64>)>,
    known: &Found,
    top: &mut TopNames,
    sink: &mut dyn FnMut(String, String),
    tops: &mut TopsMemo,
) {
    let mut of: Vec<Option<String>> = vec![None; copies.len()];
    let mut left = copies.len();
    for i in 0..known.len() {
        if left == 0 {
            break;
        }
        let r = known.get(i);
        let t = tops.get_or_ask(i, known.len(), || {
            top(&r)
                .filter(|t| !t.is_empty())
                .map(|t| t.iter().map(|n| name_hash(n)).collect())
        });
        let Some(t) = t else {
            continue;
        };
        for (k, (_, names)) in copies.iter().enumerate() {
            if of[k].is_none() && t.iter().all(|h| names.binary_search(h).is_ok()) {
                of[k] = Some(r.clone());
                left -= 1;
            }
        }
    }
    for ((copy, _), repo) in copies.into_iter().zip(of) {
        if let Some(r) = repo {
            sink(copy, r);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_indexed_top_names_give_the_first_fitting_repository_and_read_each_once() {
        let repos: Vec<String> = ["/r/a", "/r/b", "/r/c", "/r/d"].map(String::from).into();
        let tops: std::collections::HashMap<&str, Vec<&str>> = [
            ("/r/a", vec!["x", "y"]),
            ("/r/b", vec!["m", "n"]),
            ("/r/c", vec!["n"]),
            ("/r/d", vec![]),
        ]
        .into();
        let mut reads = 0;
        let mut top = |r: &str| {
            reads += 1;
            tops.get(r)
                .map(|t| t.iter().map(|s| s.to_string()).collect())
        };
        let set = |v: &[&str]| -> HashSet<String> { v.iter().map(|s| s.to_string()).collect() };
        let mut t = Tops::default();
        assert_eq!(
            t.copy_of(&set(&["n", "q"]), &repos, &mut top).as_deref(),
            Some("/r/c")
        );
        assert_eq!(
            t.copy_of(&set(&["m", "n"]), &repos, &mut top).as_deref(),
            Some("/r/b")
        );
        assert_eq!(
            t.copy_of(&set(&["x", "y", "n"]), &repos, &mut top)
                .as_deref(),
            Some("/r/a")
        );
        assert_eq!(t.copy_of(&set(&["q"]), &repos, &mut top), None);
        assert_eq!(t.copy_of(&set(&["x"]), &repos, &mut top), None);
        assert_eq!(reads, 4);
    }

    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("sj-find-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn a_folder_with_every_top_name_is_a_plain_copy_of_the_first_repo_that_fits() {
        let root = tmp("copies");
        for d in ["copy", "other", "repo"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        fs::write(root.join("copy/a.txt"), "").unwrap();
        fs::write(root.join("copy/b.txt"), "").unwrap();
        fs::write(root.join("other/a.txt"), "").unwrap();
        let known = vec![root.join("repo").to_string_lossy().into_owned()];
        let plain: Vec<String> = ["copy", "other", "repo"]
            .iter()
            .map(|d| root.join(d).to_string_lossy().into_owned())
            .collect();
        let mut top = |_: &str| Some(vec!["a.txt".to_string(), "b.txt".to_string()]);
        let got = plain_copies(&plain, &known, &mut top);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].ends_with("/copy"));
        let mut none = |_: &str| None;
        assert!(plain_copies(&plain, &known, &mut none).is_empty());
        let mut empty = |_: &str| Some(Vec::new());
        assert!(plain_copies(&plain, &known, &mut empty).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn plain_copies_in_names_the_same_copies_as_plain_copies_of() {
        let root = tmp("copiesin");
        for d in ["copy", "other", "repo/.git"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        fs::write(root.join("copy/a.txt"), "").unwrap();
        fs::write(root.join("other/b.txt"), "").unwrap();
        let r = root.to_string_lossy().into_owned();
        let found = find_found(std::slice::from_ref(&r));
        let known = vec![root.join("repo").to_string_lossy().into_owned()];
        let plain = find_plain(std::slice::from_ref(&r));
        assert_eq!(plain.len(), 2, "{plain:?}");
        let mut top = |_: &str| Some(vec!["a.txt".to_string()]);
        let want = plain_copies_of(&plain, &known, &mut top);
        let got = plain_copies_in(&plain, &found, &mut top);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got, want);
        // A link to a known repository is no copy.
        std::os::unix::fs::symlink(root.join("repo"), root.join("link")).unwrap();
        let mut all = |_: &str| Some(vec![".git".to_string()]);
        let linked = vec![root.join("link").to_string_lossy().into_owned()];
        assert!(plain_copies_in(&linked, &found, &mut all).is_empty());
        assert!(plain_copies_of(&linked, &known, &mut all).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn each_repository_is_asked_once_however_many_copies_there_are() {
        let root = tmp("askonce");
        for d in ["c1", "c2", "c3", "r1/.git", "r2/.git"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        fs::write(root.join("c1/a.txt"), "").unwrap();
        fs::write(root.join("c2/b.txt"), "").unwrap();
        fs::write(root.join("c3/a.txt"), "").unwrap();
        let r = root.to_string_lossy().into_owned();
        let found = find_found(std::slice::from_ref(&r));
        let plain = find_plain(std::slice::from_ref(&r));
        assert_eq!(plain.len(), 3, "{plain:?}");
        let asked = std::cell::Cell::new(0);
        let mut top = |repo: &str| {
            asked.set(asked.get() + 1);
            Some(vec![if repo.ends_with("r1") {
                "a.txt"
            } else {
                "b.txt"
            }
            .to_string()])
        };
        let mut got = plain_copies_in(&plain, &found, &mut top);
        got.sort();
        let ends: Vec<(&str, &str)> = got
            .iter()
            .map(|(c, r)| (&c[c.len() - 2..], &r[r.len() - 2..]))
            .collect();
        assert_eq!(ends, [("c1", "r1"), ("c2", "r2"), ("c3", "r1")]);
        assert_eq!(asked.get(), 2, "one question for each repository");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn each_repository_is_asked_once_in_a_walk_however_many_groups_the_copies_make() {
        let root = tmp("askonce-groups");
        for d in ["r1/.git", "r2/.git"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        // More copies than one group holds, so the walk makes several groups.
        let copies = GROUP_COPIES * 2 + 3;
        for i in 0..copies {
            let d = root.join(format!("c{i:05}"));
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("z.txt"), "").unwrap();
        }
        let r = root.to_string_lossy().into_owned();
        let found = find_found(std::slice::from_ref(&r));
        let asked = std::cell::Cell::new(0);
        let mut top = |repo: &str| {
            asked.set(asked.get() + 1);
            Some(vec![if repo.ends_with("r1") {
                "a.txt"
            } else {
                "b.txt"
            }
            .to_string()])
        };
        let got = plain_copies_walked(std::slice::from_ref(&r), &found, &mut top);
        // No copy holds the names of a repository, so every group asks every repository.
        assert!(got.is_empty());
        assert_eq!(
            asked.get(),
            2,
            "one question for each repository, not one for each group"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn scratch_folders_are_the_entries_of_the_group_folders() {
        let root = tmp("scratch");
        for d in ["-work-a/s1", "s/42", "X--b/s2", "plain/s3"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let mut got = scratch_candidates(root.to_str().unwrap());
        got.sort();
        assert_eq!(got.len(), 3, "{got:?}");
        assert!(got.iter().all(|p| !p.contains("/plain/")));
        let _ = fs::remove_dir_all(&root);
    }
}
