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

use crate::find::{find_found, plain_copies_walked, Found, TopNames, Tops};
use std::collections::{BTreeSet, HashSet};
use std::io::{BufRead, Write};
use std::path::PathBuf;

/// The file of the settings folder that holds the list.
pub const FOUND_FILE: &str = "walk-found.list";
pub const MAX_AGE_MS: i64 = 60 * 60 * 1000;
/// Past this many folders named since the last walk, everything is looked for again.
const MAX_NAMED: usize = 8192;

/// What a walk takes: the repositories, and each plain copy with its repository (empty with no names reader).
pub type Finds = (Found, Vec<(String, String)>);

/// A list read from the file: when it was looked for, and what was found.
type Loaded = (i64, Found, Vec<(String, String)>);

/// Which listed folders a load looks at again.
#[derive(Clone, Copy)]
enum Check<'a> {
    All,
    Named(&'a BTreeSet<String>),
}

impl Check<'_> {
    /// Whether the listed `path` is looked at again: always when swept, else when it or a folder inside it was named.
    fn wants(&self, path: &str) -> bool {
        match self {
            Check::All => true,
            Check::Named(named) => {
                !named.is_empty()
                    && (named.contains(path) || {
                        let inside = format!("{path}/");
                        named
                            .range(inside.clone()..)
                            .next()
                            .is_some_and(|n| n.starts_with(&inside))
                    })
            }
        }
    }
}

/// The folders to look at again.
struct Named<'a> {
    folders: &'a BTreeSet<String>,
    /// When the list was looked for: a folder changed or renamed since is looked at too.
    since: i64,
    /// Every folder right under a root is looked into, not only the changed ones.
    sweep: bool,
}

#[derive(Debug)]
pub struct FindCache {
    file: PathBuf,
    /// The folders events named since the list was last brought up to date.
    named: BTreeSet<String>,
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
            named: BTreeSet::new(),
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
                self.named.insert(folder.clone());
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
        if let Some((at, found, mut plain)) = self.load(
            roots,
            now,
            if sweep {
                Check::All
            } else {
                Check::Named(&named)
            },
        ) {
            if sweep {
                named.extend(self.roots.iter().cloned());
            }
            if named.is_empty() {
                return (found, plain);
            }
            if named.len() <= MAX_NAMED {
                let mut repos: Vec<String> = (0..found.len()).map(|i| found.get(i)).collect();
                let listed = repos.len();
                let named = Named {
                    folders: &named,
                    since: at,
                    sweep,
                };
                let changed = update(roots, &mut repos, &mut plain, &named, top.as_deref_mut());
                let found = if repos.len() > listed {
                    Found::from_paths(roots, &repos)
                } else {
                    found
                };
                if changed {
                    let _ = self.save(roots, &found, &plain, at);
                }
                return (found, plain);
            }
        }
        let found = find_found(roots);
        let plain = top.map_or_else(Vec::new, |top| plain_copies_walked(roots, &found, top));
        // A list that cannot be written is looked for again at the next walk.
        let _ = self.save(roots, &found, &plain, now);
        (found, plain)
    }

    /// The next walk, of this process or the next, looks for the repositories and copies again.
    pub fn outdate(&mut self) {
        // An empty file is not a list. One that cannot be written is read again, and the removal checked again.
        let _ = crate::replace::replace_private(&self.file, |_| Ok(()));
    }

    fn save(
        &self,
        roots: &[String],
        found: &Found,
        plain: &[(String, String)],
        now: i64,
    ) -> std::io::Result<()> {
        // A name with a tab or a line break cannot be written a line each: such a list is not kept.
        let odd = |s: &str| s.contains(['\n', '\t']);
        if (0..found.len()).any(|i| odd(&found.get(i)))
            || plain.iter().any(|(c, r)| odd(c) || odd(r))
        {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        crate::replace::replace_private(&self.file, |w| {
            writeln!(w, "{}", head(roots, now))?;
            for i in 0..found.len() {
                writeln!(w, "R\t{}", found.get(i))?;
            }
            for (copy, repo) in plain {
                writeln!(w, "P\t{copy}\t{repo}")?;
            }
            writeln!(w, "E\t{}", found.len() + plain.len())
        })
    }

    /// The file's list; `None` when it is missing, damaged, an hour old or made under other roots.
    /// `check` says which listed folders are looked at again: all of them when the list is swept, else only those an
    /// event named (or one inside them); the rest stand as listed, as events have watched them since.
    fn load(&self, roots: &[String], now: i64, check: Check) -> Option<Loaded> {
        let file = std::fs::File::open(&self.file).ok()?;
        let mut lines = std::io::BufReader::new(file).lines();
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
        let mut repos = Vec::new();
        let mut plain = Vec::new();
        let mut n_lines = 0;
        for line in lines {
            let line = line.ok()?;
            if let Some(repo) = line.strip_prefix("R\t") {
                n_lines += 1;
                if !check.wants(repo) || dot_git(repo).is_ok_and(|m| m.is_dir()) {
                    repos.push(repo.to_string());
                }
            } else if let Some(pair) = line.strip_prefix("P\t") {
                let (copy, repo) = pair.split_once('\t')?;
                n_lines += 1;
                if !check.wants(copy)
                    || dot_git(copy).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                {
                    plain.push((copy.to_string(), repo.to_string()));
                }
            } else {
                let n: usize = line.strip_prefix("E\t")?.parse().ok()?;
                return (n == n_lines).then(|| (at, Found::from_paths(roots, &repos), plain));
            }
        }
        None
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
    repos: &mut Vec<String>,
    plain: &mut Vec<(String, String)>,
    named: &Named,
    mut top: Option<&mut TopNames>,
) -> bool {
    use std::os::unix::fs::MetadataExt;
    let mut known: HashSet<String> = repos.iter().cloned().collect();
    let mut changed = false;
    let mut tops = Tops::default();
    for root in roots {
        let root = root.trim_end_matches('/');
        // Events spell a path as it resolves; the list spells a repository as its root is spelled.
        let Ok(real) = std::fs::canonicalize(root) else {
            continue;
        };
        let real = real.to_string_lossy().into_owned();
        let mut stack: Vec<(String, usize)> = named
            .folders
            .iter()
            .filter_map(|n| {
                let d = depth(n, &real)?;
                Some((format!("{root}{}", &n[real.len()..]), d))
            })
            .collect();
        let mut looked: Vec<(String, bool)> = Vec::new();
        while let Some((folder, d)) = stack.pop() {
            if d > 0 {
                let git = dot_git(&folder);
                let repo = git.as_ref().is_ok_and(|m| m.is_dir());
                if repo && known.insert(folder.clone()) {
                    repos.push(folder.clone());
                    changed = true;
                }
                // Matched once every new repository is known.
                looked.push((folder.clone(), repo));
                // As the finder: nothing under a repository is listed.
                if repo {
                    continue;
                }
            }
            // With no sweep the events name each folder made or changed: the root itself, which any change under it
            // names, is not read child by child.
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
        for (folder, repo) in looked {
            let spelled = format!("{real}{}", &folder[root.len()..]);
            let before = plain.iter().position(|(c, _)| *c == spelled);
            let in_checkout =
                std::iter::successors(Some(folder.as_str()), |at| at.rsplit_once('/').map(|p| p.0))
                    .take_while(|at| at.len() > root.len())
                    .any(|at| dot_git(at).is_ok());
            let copy = match top.as_deref_mut().filter(|_| !repo) {
                Some(top) if !in_checkout => std::fs::read_dir(&folder).ok().and_then(|rd| {
                    let names: HashSet<String> = rd
                        .flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect();
                    tops.copy_of(&names, repos, top)
                }),
                _ => None,
            };
            match (before, copy) {
                (Some(i), None) => {
                    plain.remove(i);
                    changed = true;
                }
                (None, Some(repo)) => {
                    plain.push((spelled, repo));
                    changed = true;
                }
                _ => {}
            }
        }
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
