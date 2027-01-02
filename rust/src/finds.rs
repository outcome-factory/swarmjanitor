//! The repositories and plain copies of the roots, kept in a file and found again once an hour. Finding them reads
//! every folder two deep and takes seconds of CPU, and most passes find the same.
//!
//! Events name what to find again: each folder they name, as far down as the finder reads, is looked at again, with what
//! is new or renamed under it (its change time says so), so a repository or copy made since is in the next walk's list.
//! A new repository is added to the list alone; its worktrees are read from it at each walk. A folder already there that
//! it makes a copy of, and a dropped event (the temporary folders drop them all the time), wait for the hourly look. What an old list can
//! cost is only time, because every removal reads the disk again (`ownnow.rs`): a repository that lost its `.git` folder
//! and a copy that gained one are also left out as the file is read. A restart reads the same file: its first lines say
//! when it was looked and under which roots.

use crate::find::{find_found, plain_copies_each, Found, TopNames, Tops};
use crate::plainset::{PlainBuilder, PlainSet};
use std::collections::HashSet;
use std::io::{BufRead, Write};
use std::path::PathBuf;

/// The file of the settings folder that holds the list.
pub const FOUND_FILE: &str = "walk-found.list";
pub const MAX_AGE_MS: i64 = 60 * 60 * 1000;
/// Past this many folders named since the last walk, everything is looked for again.
const MAX_NAMED: usize = 8192;

/// The folders events named, held as one text of paths and a sorted list of their hashes (a replay at a start names
/// thousands of them, and a set of separate strings held about a megabyte through the first walk).
#[derive(Debug, Default)]
struct NamedSet {
    /// The paths, each followed by a newline (a folder name holds none that matters here: a path with one is not held).
    text: String,
    /// The sorted hashes of the paths, to hold each once.
    hashes: Vec<u64>,
}

impl NamedSet {
    fn len(&self) -> usize {
        self.hashes.len()
    }

    fn is_empty(&self) -> bool {
        self.hashes.is_empty()
    }

    fn insert(&mut self, path: &str) {
        if path.contains('\n') {
            return;
        }
        let h = crate::owners::fnv1a(path);
        if let Err(at) = self.hashes.binary_search(&h) {
            self.hashes.insert(at, h);
            self.text.push_str(path);
            self.text.push('\n');
        }
    }

    /// The paths in the order of their text, sorted and each once.
    fn sorted(&self) -> Vec<&str> {
        let mut all: Vec<&str> = self.text.lines().collect();
        all.sort_unstable();
        all
    }
}

/// What a walk takes: the repositories, and each plain copy with its repository (empty with no names reader).
pub type Finds = (Found, PlainSet);

/// A list read from the file: when it was looked for, and what was found.
type Loaded = (i64, Found, PlainSet);

/// Hands each copy and its repository to the function it is given.
type Feed<'a> = dyn FnMut(&mut dyn FnMut(&str, &str)) + 'a;

/// What an event changed in the copies of a list: the copies that are gone and the copies that are new.
#[derive(Default)]
struct Edit {
    removed: HashSet<String>,
    added: Vec<(String, String)>,
}

/// The known repositories while events bring the list up to date: the list as it was read, which is never copied into
/// a vector of paths, and the few repositories made since.
struct Repos<'a> {
    found: &'a Found,
    fresh: Vec<String>,
}

impl Repos<'_> {
    fn len(&self) -> usize {
        self.found.len() + self.fresh.len()
    }

    fn get(&self, i: usize) -> String {
        let listed = self.found.len();
        if i < listed {
            self.found.get(i)
        } else {
            self.fresh[i - listed].clone()
        }
    }

    fn push(&mut self, path: String) {
        self.fresh.push(path);
    }
}

/// The folders to look at again.
struct Named<'a> {
    folders: &'a NamedSet,
    /// When the list was looked for: a folder changed or renamed since is looked at too.
    since: i64,
    /// Every folder right under a root is looked into, not only the changed ones.
    sweep: bool,
}

#[derive(Debug)]
pub struct FindCache {
    file: PathBuf,
    /// The folders events named since the list was last brought up to date.
    named: NamedSet,
    /// The roots as they resolve, once a list was asked for: events name folders this way.
    roots: Vec<String>,
    /// Whether this process has looked over the roots: a list read at the start is swept once, for what changed while
    /// nothing was listening.
    swept: bool,
}

impl FindCache {
    pub fn new(file: PathBuf) -> FindCache {
        FindCache {
            file,
            named: NamedSet::default(),
            roots: Vec::new(),
            swept: false,
        }
    }

    /// Takes the folders an event named, to look at them again before the next walk.
    pub fn note(&mut self, folders: &[String]) {
        for folder in folders {
            if self.named.len() > MAX_NAMED {
                return;
            }
            // A folder deeper than the finder reads changes nothing in the list, so it takes no place in this one.
            if self.roots.is_empty() || self.roots.iter().any(|r| depth(folder, r).is_some()) {
                self.named.insert(folder);
            }
        }
    }

    /// Takes the folders a good replay of the event history named at a start: that history already tells what changed
    /// while nothing was listening, so the list read from the file is not swept over every root as well.
    pub fn note_replayed(&mut self, folders: &[String]) {
        self.note(folders);
        self.swept = true;
    }

    /// The list from the file while it holds, brought up to date with the folders named; else found now and written.
    pub fn get(&mut self, roots: &[String], mut top: Option<&mut TopNames>, now: i64) -> Finds {
        self.roots = roots
            .iter()
            .filter_map(|r| {
                let real = std::fs::canonicalize(r).ok()?;
                Some(real.to_string_lossy().into_owned())
            })
            .collect();
        let mut named = std::mem::take(&mut self.named);
        let sweep = !std::mem::replace(&mut self.swept, true);
        if let Some((at, found, plain)) = self.load(roots, now) {
            if sweep {
                for root in &self.roots {
                    named.insert(root);
                }
            }
            if named.is_empty() {
                return (found, plain);
            }
            if named.len() <= MAX_NAMED {
                let mut repos = Repos {
                    found: &found,
                    fresh: Vec::new(),
                };
                let named = Named {
                    folders: &named,
                    since: at,
                    sweep,
                };
                let mut edit = Edit::default();
                let changed = update(
                    roots,
                    &mut repos,
                    &plain,
                    &mut edit,
                    &named,
                    top.as_deref_mut(),
                );
                let fresh = std::mem::take(&mut repos.fresh);
                let found = if fresh.is_empty() {
                    found
                } else {
                    let mut found = found;
                    found.add(&fresh);
                    found
                };
                if changed {
                    // The list is written again with the edit, then read back: a copy the file lost is no candidate.
                    let wrote = self.write_file(roots, &found, at, &mut |emit| {
                        plain.each(&mut |c, r| {
                            if !edit.removed.contains(c) {
                                emit(c, r);
                            }
                        });
                        for (c, r) in &edit.added {
                            emit(c, r);
                        }
                    });
                    let plain = match wrote {
                        Ok(()) => self.load(roots, at).map(|l| l.2).unwrap_or_default(),
                        Err(_) => plain,
                    };
                    return (found, plain);
                }
                return (found, plain);
            }
        }
        let found = find_found(roots);
        // The copies go to the file as they are matched and are read back as a set: no list of them is held.
        let plain = match top {
            Some(top) => {
                let wrote = self.write_file(roots, &found, now, &mut |emit| {
                    plain_copies_each(roots, &found, top, &mut |c, r| emit(&c, &r));
                });
                match wrote {
                    Ok(()) => self.load(roots, now).map(|l| l.2).unwrap_or_default(),
                    Err(_) => PlainSet::default(),
                }
            }
            None => {
                // A list that cannot be written is looked for again at the next walk.
                let _ = self.write_file(roots, &found, now, &mut |_| {});
                PlainSet::default()
            }
        };
        (found, plain)
    }

    /// The next walk, of this process or the next, looks for the repositories and copies again.
    pub fn outdate(&mut self) {
        // An empty file is not a list. One that cannot be written is read again, and the removal checked again.
        let _ = crate::replace::replace_private(&self.file, |_| Ok(()));
    }

    /// Writes the list: the repositories of `found`, then the copies `feed` hands to the function it is given. A name with
    /// a tab or a line break cannot be written a line each: it is left out (fewer candidates is safe).
    fn write_file(
        &self,
        roots: &[String],
        found: &Found,
        at: i64,
        feed: &mut Feed,
    ) -> std::io::Result<()> {
        let odd = |s: &str| s.contains(['\n', '\t']);
        crate::replace::replace_private(&self.file, |w| {
            writeln!(w, "{}", head(roots, at))?;
            let mut lines = 0usize;
            for i in 0..found.len() {
                let repo = found.get(i);
                if !odd(&repo) {
                    writeln!(w, "R\t{repo}")?;
                    lines += 1;
                }
            }
            let mut failed = None;
            feed(&mut |copy, repo| {
                if failed.is_none() && !odd(copy) && !odd(repo) {
                    match writeln!(w, "P\t{copy}\t{repo}") {
                        Ok(()) => lines += 1,
                        Err(e) => failed = Some(e),
                    }
                }
            });
            if let Some(e) = failed {
                return Err(e);
            }
            writeln!(w, "E\t{lines}")
        })
    }

    /// The file's list; `None` when it is missing, damaged, an hour old or made under other roots. The copies are read
    /// twice, once to count them and check the file, once to make the set, so no vector grows by doubling.
    fn load(&self, roots: &[String], now: i64) -> Option<Loaded> {
        let open = || std::fs::File::open(&self.file).map(std::io::BufReader::new);
        let mut lines = open().ok()?.lines();
        let first = lines.next()?.ok()?;
        let at: i64 = first
            .strip_prefix("T\t")?
            .split('\t')
            .next()?
            .parse()
            .ok()?;
        if !(0..MAX_AGE_MS).contains(&now.saturating_sub(at)) || first != head(roots, at) {
            return None;
        }
        let mut repos = Found::builder(roots);
        let mut copies = 0usize;
        let mut n_lines = 0;
        let mut whole = false;
        for line in lines {
            let line = line.ok()?;
            if let Some(repo) = line.strip_prefix("R\t") {
                n_lines += 1;
                if dot_git(repo).is_ok_and(|m| m.is_dir()) {
                    repos.push(repo);
                }
            } else if let Some(pair) = line.strip_prefix("P\t") {
                pair.split_once('\t')?;
                n_lines += 1;
                copies += 1;
            } else {
                let n: usize = line.strip_prefix("E\t")?.parse().ok()?;
                whole = n == n_lines;
                break;
            }
        }
        if !whole {
            return None;
        }
        let mut plain = PlainBuilder::with_capacity(copies);
        for line in open().ok()?.lines().skip(1) {
            let line = line.ok()?;
            if let Some((copy, repo)) = line.strip_prefix("P\t").and_then(|p| p.split_once('\t')) {
                if dot_git(copy).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
                    plain.add(copy, repo);
                }
            }
        }
        Some((at, repos.finish(), plain.finish(Some(self.file.clone()))))
    }
}

/// How many names `path` lies below `root`, when the finder reads that far: at most two, none hidden and none
/// `node_modules`.
fn depth(path: &str, root: &str) -> Option<usize> {
    let rest = path.strip_prefix(root)?;
    if !rest.is_empty() && !rest.starts_with('/') {
        return None;
    }
    let names: Vec<&str> = rest.split('/').filter(|n| !n.is_empty()).collect();
    let read = names.len() <= 2
        && !names
            .iter()
            .any(|n| n.starts_with('.') || *n == "node_modules");
    read.then_some(names.len())
}

/// Looks again at the folders named and at what changed since `since` under them, and brings `plain` up to date.
/// A repository the list does not have is added to `repos`. Gives whether `repos` or `plain` changed.
fn update(
    roots: &[String],
    repos: &mut Repos,
    plain: &PlainSet,
    edit: &mut Edit,
    named: &Named,
    mut top: Option<&mut TopNames>,
) -> bool {
    use std::os::unix::fs::MetadataExt;
    // The known repositories as sorted hashes of their paths, 8 bytes each, not a set of the paths.
    let mut known: Vec<u64> = (0..repos.len())
        .map(|i| crate::owners::fnv1a(&repos.get(i)))
        .collect();
    known.sort_unstable();
    let mut changed = false;
    let mut tops = Tops::default();
    for root in roots {
        let root = root.trim_end_matches('/');
        // Events spell a path as it resolves; the list spells a repository as its root is spelled.
        let Ok(real) = std::fs::canonicalize(root) else {
            continue;
        };
        let real = real.to_string_lossy().into_owned();
        // The folders are walked twice, so the list of every folder looked at is never held: the first walk learns the
        // new repositories, the second matches each folder with the repositories all known by then.
        let walk = |on: &mut dyn FnMut(&str)| {
            // One named folder at a time, the last first, so the list of them is never held twice.
            let sorted = named.folders.sorted();
            for n in sorted.iter().rev() {
                let Some(d) = depth(n, &real) else {
                    continue;
                };
                let mut stack: Vec<(String, usize)> =
                    vec![(format!("{root}{}", &n[real.len()..]), d)];
                while let Some((folder, d)) = stack.pop() {
                    if d > 0 {
                        on(&folder);
                        // As the finder: nothing under a repository is listed.
                        if dot_git(&folder).is_ok_and(|m| m.is_dir()) {
                            continue;
                        }
                    }
                    // With no sweep the events name each folder made or changed: the root itself, which any change
                    // under it names, is not read child by child.
                    if d >= 2 || (d == 0 && !named.sweep) {
                        continue;
                    }
                    let Ok(rd) = std::fs::read_dir(&folder) else {
                        continue;
                    };
                    for e in rd.flatten() {
                        if !e.file_type().is_ok_and(|t| t.is_dir()) {
                            continue;
                        }
                        let child = e.path().to_string_lossy().into_owned();
                        let fresh = e
                            .metadata()
                            .is_ok_and(|m| m.ctime().saturating_mul(1000) >= named.since - 2000);
                        if (fresh || named.sweep && d == 0) && depth(&child, root) == Some(d + 1) {
                            stack.push((child, d + 1));
                        }
                    }
                }
            }
        };
        walk(&mut |folder| {
            if dot_git(folder).is_ok_and(|m| m.is_dir()) {
                let h = crate::owners::fnv1a(folder);
                if let Err(at) = known.binary_search(&h) {
                    known.insert(at, h);
                    repos.push(folder.to_string());
                    changed = true;
                }
            }
        });
        walk(&mut |folder| {
            let repo = dot_git(folder).is_ok_and(|m| m.is_dir());
            let spelled = format!("{real}{}", &folder[root.len()..]);
            let before = plain.contains(&spelled) && !edit.removed.contains(&spelled)
                || edit.added.iter().any(|(c, _)| *c == spelled);
            let in_checkout =
                std::iter::successors(Some(folder), |at| at.rsplit_once('/').map(|p| p.0))
                    .take_while(|at| at.len() > root.len())
                    .any(|at| dot_git(at).is_ok());
            let copy = match top.as_deref_mut().filter(|_| !repo) {
                Some(top) if !in_checkout => std::fs::read_dir(folder).ok().and_then(|rd| {
                    let names: HashSet<String> = rd
                        .flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect();
                    tops.copy_of_at(&names, repos.len(), &|i| repos.get(i), top)
                }),
                _ => None,
            };
            match (before, copy) {
                (true, None) => {
                    edit.added.retain(|(c, _)| *c != spelled);
                    edit.removed.insert(spelled);
                    changed = true;
                }
                (false, Some(repo)) => {
                    edit.removed.remove(&spelled);
                    edit.added.push((spelled, repo));
                    changed = true;
                }
                _ => {}
            }
        });
    }
    changed
}

/// The first line: when the folders were looked at, and under which roots.
fn head(roots: &[String], at: i64) -> String {
    format!("T\t{at}\t{}", crate::owners::fnv1a(&roots.join("\n")))
}

fn dot_git(folder: &str) -> std::io::Result<std::fs::Metadata> {
    std::fs::symlink_metadata(format!("{folder}/.git"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("sj-finds-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(p.join("root/one/.git")).unwrap();
        p
    }

    /// A list made a minute from now, so the folders made next are older than the list and only a sweep reaches them.
    fn with_late_repo(tag: &str, replayed: bool) -> usize {
        let base = tree(tag);
        let roots = vec![base.join("root").to_string_lossy().into_owned()];
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
            + 60_000;
        let list = base.join("list");
        FindCache::new(list.clone()).get(&roots, None, at);
        std::fs::create_dir_all(base.join("root/two/.git")).unwrap();
        // A new process reads the list from the file.
        let mut cache = FindCache::new(list);
        if replayed {
            cache.note_replayed(&[]);
        }
        let (found, _) = cache.get(&roots, None, at + 1);
        let _ = std::fs::remove_dir_all(&base);
        found.len()
    }

    #[test]
    fn a_list_read_at_the_start_is_swept_unless_a_good_replay_named_what_changed() {
        assert_eq!(with_late_repo("swept", false), 2);
        assert_eq!(with_late_repo("replayed", true), 1);
    }
}
