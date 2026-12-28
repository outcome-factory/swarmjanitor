//! The `temp-clones` rule, ported from `src/clones.mjs`, `src/rules/temp-clones.mjs` and the `clone` kind of
//! `src/judge.mjs`: the finder of each git clone inside the scratch root, the shared temp folder and the user's temp
//! folder, and the kind's checks in the Node order. The clone is the item; the files beside it stay. What only git can
//! say (unsaved work, the remotes, the commits) is asked by `gitcli::GitCli::clone_keep`, and only after every cheaper
//! check has passed, so a turn that finds no clone starts no program. A check that fails or cannot run keeps the clone.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use crate::foldrules::keep;
use crate::judge::{change_after, in_use, Change, Look};
use crate::liveness::within;
use crate::types::Verdict;

/// The deepest level a clone is looked for (1 = right inside a root).
pub const CLONE_DEPTH: usize = 6;
/// The most folders one root's walk visits.
pub const CLONE_VISITS: usize = 20_000;
/// The default quiet hours (`CLONE_QUIET_HOURS`).
pub const QUIET_HOURS: i64 = 3;
const HOUR_MS: i64 = 3_600_000;
/// A folder of the factory's own: a clone kept there is the factory's.
const FACTORY_FOLDER: &str = ".outcome-factory";

/// One clone found: its path (real), the user it must belong to, the real roots it was found in, and whether another
/// clone found beside it borrows its objects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneFound {
    pub path: String,
    pub uid: u32,
    pub roots: Vec<String>,
    pub lent: bool,
}

fn holds_git_folder(path: &Path) -> bool {
    fs::symlink_metadata(path.join(".git")).is_ok_and(|m| m.is_dir())
}

/// A path with `.` and `..` folded away, as Node's `resolve` leaves it.
fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The objects folders a clone borrows from (`objects/info/alternates`), as absolute paths.
fn borrowed_objects(path: &Path) -> Vec<PathBuf> {
    let objects = path.join(".git").join("objects");
    let Ok(text) = fs::read_to_string(objects.join("info").join("alternates")) else {
        return Vec::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| lexical(&objects.join(l)))
        .collect()
}

/// The clones inside `roots` (a root that is not there adds nothing), at any depth up to `CLONE_DEPTH`.
pub fn find_clones(roots: &[String], uid: u32) -> Vec<CloneFound> {
    let mut real: Vec<String> = Vec::new();
    for r in roots.iter().filter(|r| !r.is_empty()) {
        if let Ok(c) = fs::canonicalize(r) {
            let c = c.to_string_lossy().to_string();
            if !real.contains(&c) {
                real.push(c);
            }
        }
    }
    let mut clones: Vec<CloneFound> = Vec::new();
    for root in &real {
        let mut visits = 0usize;
        walk(Path::new(root), 1, &mut visits, &mut |p| {
            let path = p.to_string_lossy().to_string();
            if clones.iter().any(|c| c.path == path) {
                return false;
            }
            clones.push(CloneFound {
                path,
                uid,
                roots: real.clone(),
                lent: false,
            });
            false
        });
    }
    let objects: Vec<(PathBuf, usize)> = clones
        .iter()
        .enumerate()
        .map(|(i, c)| (Path::new(&c.path).join(".git").join("objects"), i))
        .collect();
    let mut lent: Vec<usize> = Vec::new();
    for (i, c) in clones.iter().enumerate() {
        for from in borrowed_objects(Path::new(&c.path)) {
            let hit = objects
                .iter()
                .find(|(o, _)| *o == from)
                .or_else(|| objects.iter().find(|(o, _)| from.starts_with(o)));
            if let Some((_, j)) = hit {
                if *j != i {
                    lent.push(*j);
                }
            }
        }
    }
    for j in lent {
        clones[j].lent = true;
    }
    clones
}

/// The folders under `dir` down to `CLONE_DEPTH`, never into a link, node_modules or a found clone.
fn walk(dir: &Path, depth: usize, visits: &mut usize, found: &mut dyn FnMut(&Path) -> bool) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        if !e.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        if e.file_name() == "node_modules" {
            continue;
        }
        *visits += 1;
        if *visits > CLONE_VISITS {
            return;
        }
        let path = e.path();
        if holds_git_folder(&path) {
            found(&path);
            continue;
        }
        if depth < CLONE_DEPTH {
            walk(&path, depth + 1, visits, found);
        }
    }
}

/// The checks of the `clone` kind in the Node order, then the answer. `saved` asks git (`GitCli::clone_keep`): the
/// keep it names, or `None` when every commit is held and nothing is unsaved.
pub fn judge_clone(
    c: &CloneFound,
    look: &Look,
    quiet_hours: i64,
    saved: &dyn Fn(&CloneFound) -> Option<String>,
) -> Verdict {
    if !look.read {
        return keep("the look could not be read, so the judge leaves the item alone");
    }
    let path = Path::new(&c.path);
    // cloneIsPlain
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() || !m.is_dir() => {
            return keep("not a plain directory");
        }
        Ok(m) if m.uid() != c.uid => return keep("owned by another user"),
        Ok(_) if !holds_git_folder(path) => return keep("not a git clone"),
        Ok(_) => {}
        Err(_) => return keep("not a git clone"),
    }
    // cloneInPlace
    if c.path.split('/').any(|n| n == FACTORY_FOLDER) {
        return keep("a clone the factory keeps in its own repository folder");
    }
    if !c.roots.iter().any(|r| c.path != *r && within(&c.path, r)) {
        return keep("it is not inside a scratch or temp folder");
    }
    // cloneQuiet
    if !matches!(
        change_after(&c.path, look.now_ms - quiet_hours * HOUR_MS),
        Change::Nothing
    ) {
        return keep("something in it or in its git folder changed within the quiet hours, or that could not be checked");
    }
    // cloneNotInUse
    if let Some(w) = in_use(&c.path, look) {
        return keep(w);
    }
    // cloneSaved
    if let Some(w) = saved(c) {
        return keep(&w);
    }
    let about = crate::rulejudge::rule("temp-clones").map_or("", |r| r.about.as_str());
    Verdict::Remove(format!("rule temp-clones: {about}; it is a clone whose every commit a host remote's branches hold, or its source folder on this Mac holds on a branch or tag now, nothing in it is unsaved or in use, and it was quiet for the quiet hours"))
}
