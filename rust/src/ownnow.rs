//! Whether a folder may be removed, decided again from the disk just before the delete.
//!
//! The walk's lists name the rule a folder is judged under, and a list can be old, empty or missing (`finds.rs`): a plain
//! copy or a repository made since would go with the folder around it. So for each path about to be removed, and only
//! those, this reads the whole tree and asks what the disk holds now. Nothing is taken from a saved list. When the path
//! is, holds or lies in something another rule owns, or a part of it cannot be read, it stays.

use crate::find::{find_found, linked_worktrees, TopNames, Tops};
use std::collections::HashSet;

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

/// The repositories and linked worktrees, looked for when the first path is asked.
struct Seen {
    repos: Vec<String>,
    worktrees: Vec<String>,
    tops: Tops,
}

impl Seen {
    /// Whether a folder with these names is a copy of a repository: the test of the plain-copy finder.
    fn is_copy(&mut self, names: &HashSet<String>, top: &mut TopNames) -> bool {
        self.tops.copy_of(names, &self.repos, top).is_some()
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

/// The names in `folder` and the folders among them (never a link), or `None` when a part cannot be read.
fn list(folder: &str) -> Option<(HashSet<String>, Vec<String>)> {
    let (mut names, mut folders) = (HashSet::new(), Vec::new());
    for entry in std::fs::read_dir(folder).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().ok()?.is_dir() {
            folders.push(format!("{folder}/{name}"));
        }
        names.insert(name);
    }
    Some((names, folders))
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
        let seen = self.seen.get_or_insert_with(|| {
            let found = find_found(places.roots);
            let repos: Vec<String> = (0..found.len()).map(|i| found.get(i)).collect();
            let worktrees = linked_worktrees(&repos);
            Seen {
                repos,
                worktrees,
                tops: Default::default(),
            }
        });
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
                || seen
                    .repos
                    .iter()
                    .chain(&seen.worktrees)
                    .any(|r| r != path && within(path, r)))
        {
            return Some("it lies in a repository or checkout now");
        }
        // Lies in a copy.
        let mut at = above;
        while let Some(top) = top.as_deref_mut() {
            if at.is_empty() || places.roots.iter().any(|r| within(r, at)) {
                break;
            }
            if !places.in_checkout(at) {
                match list(at) {
                    Some((names, _)) if seen.is_copy(&names, top) => {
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
        // What it holds: one read of the whole tree. The flag says the folder is part of a checkout.
        let mut stack = vec![(path.to_string(), places.in_checkout(path))];
        while let Some((folder, in_checkout)) = stack.pop() {
            let Some((names, folders)) = list(&folder) else {
                return Some("a part of it could not be read");
            };
            let inside = folder != path;
            let git = names.iter().any(|n| n.eq_ignore_ascii_case(".git"));
            let bare = ["HEAD", "objects", "refs"]
                .iter()
                .all(|part| names.iter().any(|n| n.eq_ignore_ascii_case(part)));
            if inside && !asks_git && (git || bare) {
                return Some("it holds a repository or checkout now");
            }
            let in_checkout = in_checkout || git || bare;
            // The path itself may be the plain-copy rule's own copy.
            if !in_checkout && (inside || rule != "plain-copies") {
                if let Some(top) = top.as_deref_mut() {
                    if seen.is_copy(&names, top) {
                        return Some("it is or holds a copy of a repository now");
                    }
                }
            }
            stack.extend(
                folders
                    .into_iter()
                    .filter(|f| !f.ends_with("/.git"))
                    .map(|f| (f, in_checkout)),
            );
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
