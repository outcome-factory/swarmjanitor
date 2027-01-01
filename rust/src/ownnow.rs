//! Whether a folder may be removed, decided again from the disk just before the delete.
//!
//! The walk's lists name the rule a folder is judged under, and a list can be old, empty or missing (`finds.rs`): a plain
//! copy or a repository made since would go with the folder around it. So for each path about to be removed, and only
//! those, this reads the whole tree and asks what the disk holds now. Nothing is taken from a saved list. When the path
//! is, holds or lies in something another rule owns, or a part of it cannot be read, it stays.

use crate::find::{each_found, linked_worktrees, name_hash, TopNames};

/// The places of one walk.
pub struct Places<'a> {
    pub roots: &'a [String],
    /// Claude's scratch root, as it resolves.
    pub scratch_root: Option<&'a str>,
    /// The temp folders and backstop roots: never removed, nor anything that holds one.
    pub temp_roots: Vec<&'a str>,
    /// The boards' worktree and work folders: never removed, nor anything that holds one.
    pub boards: Vec<String>,
}

/// The top-level names of the known repositories that have a remote default branch, as sorted hashes of the names, one
/// block for all: tens of thousands of repositories are held as a few words each, never as text.
#[derive(Default)]
struct RepoTops {
    words: Vec<u64>,
    /// Where the words of each repository end.
    ends: Vec<u32>,
    /// The smallest word of each repository, with its place, sorted: a folder is matched by its own names.
    by_least: Vec<(u64, u32)>,
}

impl RepoTops {
    fn add(&mut self, names: Option<Vec<String>>) {
        let Some(names) = names.filter(|n| !n.is_empty()) else {
            return;
        };
        let mut hashes: Vec<u64> = names.iter().map(|n| name_hash(n)).collect();
        hashes.sort_unstable();
        self.by_least.push((hashes[0], self.ends.len() as u32));
        self.words.extend(hashes);
        self.ends.push(self.words.len() as u32);
    }

    fn finish(&mut self) {
        self.by_least.sort_unstable();
    }

    /// Whether the names `have` (hashes, sorted) hold every top-level name of one of the repositories.
    fn fit(&self, have: &[u64]) -> bool {
        let fits = |j: usize| {
            let from = if j == 0 { 0 } else { self.ends[j - 1] as usize };
            self.words[from..self.ends[j] as usize]
                .iter()
                .all(|h| have.binary_search(h).is_ok())
        };
        if have.len() > self.ends.len() {
            return (0..self.ends.len()).any(fits);
        }
        have.iter().any(|h| {
            let at = self.by_least.partition_point(|(least, _)| least < h);
            self.by_least[at..]
                .iter()
                .take_while(|(least, _)| least == h)
                .any(|(_, j)| fits(*j as usize))
        })
    }
}

/// The repositories and linked worktrees, looked for when the first path is asked.
struct Seen {
    /// The hashes of the repositories' paths, sorted: a path is asked by its ancestors, and no path is held.
    repos: Vec<u64>,
    worktrees: Vec<String>,
    tops: RepoTops,
}

impl Seen {
    /// Walks the roots once; each repository is named, its worktrees listed and its top-level names read as it is found.
    fn read(roots: &[String], mut top: Option<&mut TopNames>) -> Seen {
        let mut seen = Seen {
            repos: Vec::new(),
            worktrees: Vec::new(),
            tops: RepoTops::default(),
        };
        each_found(roots, &mut |repo| {
            seen.repos.push(name_hash(repo));
            seen.worktrees.extend(linked_worktrees([repo]));
            if let Some(top) = top.as_deref_mut() {
                seen.tops.add(top(repo));
            }
        });
        seen.repos.sort_unstable();
        seen.repos.dedup();
        seen.tops.finish();
        seen
    }

    /// Whether a folder with these names is a copy of a repository: the test of the plain-copy finder.
    fn is_copy(&self, have: &[u64]) -> bool {
        self.tops.fit(have)
    }

    /// Whether `path` lies under a known repository.
    fn holds(&self, path: &str) -> bool {
        path.match_indices('/')
            .filter(|(at, _)| *at > 0)
            .any(|(at, _)| self.repos.binary_search(&name_hash(&path[..at])).is_ok())
    }
}

pub struct OwnNow<'a> {
    places: Places<'a>,
    seen: Option<Seen>,
}

/// Whether `path` is `folder` or lies under it.
fn within(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder.trim_end_matches('/'))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn has_git(path: &str) -> bool {
    !std::fs::symlink_metadata(format!("{path}/.git"))
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |p| p.0)
}

/// What one read of a folder gives: the sorted hashes of its names (a folder of tens of thousands of names is held as
/// 8 bytes each, never as text), whether the names say a checkout (`.git`) or a bare repository (`HEAD`, `objects`,
/// `refs`), and, when asked, the names of the folders among them (never a link), each after a NUL.
struct Listing {
    have: Vec<u64>,
    git: bool,
    bare: bool,
    folders: String,
}

/// The listing of `folder`, or `None` when a part cannot be read.
fn list(folder: &str, with_folders: bool) -> Option<Listing> {
    let mut l = Listing {
        have: Vec::new(),
        git: false,
        bare: false,
        folders: String::new(),
    };
    let mut bare = [false; 3];
    for entry in std::fs::read_dir(folder).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // A folder named `.git` is never entered.
        if with_folders && entry.file_type().ok()?.is_dir() && name != ".git" {
            l.folders.push('\0');
            l.folders.push_str(&name);
        }
        l.git |= name.eq_ignore_ascii_case(".git");
        for (i, part) in ["HEAD", "objects", "refs"].iter().enumerate() {
            bare[i] |= name.eq_ignore_ascii_case(part);
        }
        l.have.push(name_hash(&name));
    }
    l.bare = bare.iter().all(|b| *b);
    l.have.sort_unstable();
    l.have.dedup();
    Some(l)
}

impl Places<'_> {
    /// Whether `path` or a folder above it, below its root, has a `.git`.
    fn in_checkout(&self, path: &str) -> bool {
        let mut at = path;
        while !at.is_empty() && !self.roots.iter().any(|r| within(r, at)) {
            if has_git(at) {
                return true;
            }
            at = parent(at);
        }
        false
    }

    /// Why `path` stays for where it is, whatever it holds.
    fn placed(&self, path: &str, rule: &str) -> Option<&'static str> {
        if let Some(scratch) = self.scratch_root {
            let scratch = scratch.trim_end_matches('/');
            if within(scratch, path) || parent(path) == scratch {
                return Some("it is or holds a scratch group folder now");
            }
            if parent(parent(path)) == scratch && rule != "session-scratch" {
                return Some("it is a session scratch folder now");
            }
        }
        if self.temp_roots.iter().any(|t| within(t, path)) {
            return Some("it is or holds a temp folder");
        }
        if self.boards.iter().any(|b| within(b, path)) {
            return Some("it is or holds a board's folder");
        }
        self.roots
            .iter()
            .any(|r| within(r, path))
            .then_some("it is or holds a folder the walk starts from")
    }
}

impl<'a> OwnNow<'a> {
    pub fn new(places: Places<'a>) -> OwnNow<'a> {
        OwnNow { places, seen: None }
    }

    /// Why `path`, about to be removed under `rule`, stays; `None` when it may go.
    pub fn keeps(
        &mut self,
        path: &str,
        rule: Option<&str>,
        mut top: Option<&mut TopNames>,
    ) -> Option<&'static str> {
        let rule = rule.unwrap_or("");
        if let Some(why) = self.places.placed(path, rule) {
            return Some(why);
        }
        // The fresh look of these rules reads the whole folder and asks git about every repository and checkout in it,
        // so a pushed clone in a temp or scratch folder goes with it.
        let asks_git = matches!(
            rule,
            "temp-entries" | "private-tmp-folders" | "session-scratch"
        );
        // These take a folder for where it is, so what lies around it must not be someone's work.
        let by_place = asks_git || matches!(rule, "" | "no-rule-folder");
        let places = &self.places;
        // With no reader of the repositories' names no folder is a copy of one.
        let has_top = top.is_some();
        let seen = self
            .seen
            .get_or_insert_with(|| Seen::read(places.roots, top.as_deref_mut()));
        if seen.worktrees.iter().any(|w| w == path) && rule != "worktrees" {
            return Some("it is a linked worktree now");
        }
        if seen.worktrees.iter().any(|w| w != path && within(w, path)) {
            return Some("it holds a linked worktree now");
        }
        if matches!(rule, "" | "no-rule-folder" | "plain-copies") && has_git(path) {
            return Some("it is a repository or checkout now");
        }
        let above = parent(path);
        if by_place
            && (places.in_checkout(above)
                || seen.holds(path)
                || seen.worktrees.iter().any(|r| r != path && within(path, r)))
        {
            return Some("it lies in a repository or checkout now");
        }
        // Lies in a copy.
        let mut at = above;
        while has_top {
            if at.is_empty() || places.roots.iter().any(|r| within(r, at)) {
                break;
            }
            if !places.in_checkout(at) {
                match list(at, false) {
                    Some(l) if seen.is_copy(&l.have) => {
                        return Some("it lies in a copy of a repository now");
                    }
                    Some(_) => {}
                    None => return Some("a folder around it could not be read"),
                }
            }
            at = parent(at);
        }
        if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
            return None;
        }
        // What it holds: one read of the whole tree, a folder at a time. The flag says the folder is part of a checkout.
        // A folder's subfolders wait as their names in one text, never as paths, and each is taken last first.
        let mut frames: Vec<(String, String, bool)> = Vec::new();
        let mut next = Some((path.to_string(), places.in_checkout(path)));
        loop {
            let (folder, in_checkout) = match next.take() {
                Some(n) => n,
                None => {
                    let mut found = None;
                    while let Some((base, kids, held)) = frames.last_mut() {
                        if let Some(at) = kids.rfind('\0') {
                            found = Some((format!("{base}/{}", &kids[at + 1..]), *held));
                            kids.truncate(at);
                            break;
                        }
                        frames.pop();
                    }
                    match found {
                        Some(n) => n,
                        None => break,
                    }
                }
            };
            let Some(l) = list(&folder, true) else {
                return Some("a part of it could not be read");
            };
            let inside = folder != path;
            if inside && !asks_git && (l.git || l.bare) {
                return Some("it holds a repository or checkout now");
            }
            let in_checkout = in_checkout || l.git || l.bare;
            // The path itself may be the plain-copy rule's own copy.
            if !in_checkout && (inside || rule != "plain-copies") {
                if has_top && seen.is_copy(&l.have) {
                    return Some("it is or holds a copy of a repository now");
                }
            }
            frames.push((folder, l.folders, in_checkout));
        }
        None
    }
}

/// Why a process keeps `path`: one works in or under it, or one's command line names it. A working folder has no open
/// file to show it. Asked of every rule, in the look just before the delete.
pub fn in_use<'a>(
    path: &str,
    cwds: &[String],
    commands: impl Iterator<Item = &'a str> + Clone,
) -> Option<&'static str> {
    let mut forms = vec![path.to_string()];
    if let Ok(real) = std::fs::canonicalize(path) {
        forms.push(real.to_string_lossy().into_owned());
    }
    // A process names a temp folder by the short path of its link too (`/var/...` for `/private/var/...`).
    let short: Vec<String> = forms
        .iter()
        .filter(|f| f.starts_with("/private/var/") || f.starts_with("/private/tmp/"))
        .map(|f| f["/private".len()..].to_string())
        .collect();
    forms.extend(short);
    if forms.iter().any(|f| cwds.iter().any(|cwd| within(cwd, f))) {
        return Some("a process works inside it");
    }
    forms
        .iter()
        .any(|f| commands.clone().any(|c| c.contains(f.as_str())))
        .then_some("a live process names it")
}
