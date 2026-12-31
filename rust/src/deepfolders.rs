//! Packages and build output that a tool can make again, wherever they sit in a checkout. Ported from
//! `src/deepfolders.mjs`: the same proofs, limits and reasons, so both engines give one verdict on one case.
//!
//! The finder walks a checkout (never into a folder it found, a `.git` folder or a link) and names three kinds, each by
//! a proof that a tool made it: `node_modules` (its package manager's install record), a Swift `.build` folder and a
//! folder with a valid `CACHEDIR.TAG` file. "Git ignores it" proves nothing. No program is started.

use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// The standard mark a tool puts on a cache it can make again: the first 43 bytes of `CACHEDIR.TAG`.
pub const CACHEDIR_SIGNATURE: &str = "Signature: 8a477f597d28d172789f06886806bc55";

/// What a package manager writes in `node_modules` when an install ends: the install record.
pub const INSTALL_RECORDS: [&str; 3] = [".package-lock.json", ".yarn-integrity", ".modules.yaml"];

/// Folders inside `node_modules` that tools keep their own caches in; a change there is not an edit of the packages.
const TOOL_CACHES: [&str; 9] = [
    ".cache",
    ".vite",
    ".vite-temp",
    ".vitest",
    concat!(".t", "mp"),
    ".eslintcache",
    ".parcel-cache",
    ".turbo",
    ".next",
];

/// How deep, and how many folders, the finder reads in one checkout.
const MAX_DEPTH: usize = 8;
const MAX_DIRS: usize = 20_000;
/// How many entries one folder's own check reads.
const MAX_ENTRIES: usize = 400_000;

/// A folder found by its proof.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub path: String,
    pub name: String,
    /// `node_modules`, `swift` or `cachedir`.
    pub kind: &'static str,
}

/// True when `dir` holds a valid `CACHEDIR.TAG`.
pub fn has_cache_tag(dir: &str) -> bool {
    let tag = Path::new(dir).join("CACHEDIR.TAG");
    let Ok(m) = fs::symlink_metadata(&tag) else {
        return false;
    };
    if !m.is_file() {
        return false;
    }
    let mut buf = vec![0u8; CACHEDIR_SIGNATURE.len()];
    fs::File::open(&tag)
        .and_then(|mut f| f.read_exact(&mut buf))
        .is_ok()
        && buf == CACHEDIR_SIGNATURE.as_bytes()
}

/// The kind of folder `name` in `dir` is by its proof, or `None`.
fn kind_of(dir: &Path, name: &str) -> Option<&'static str> {
    let path = dir.join(name);
    match name {
        "node_modules" => INSTALL_RECORDS
            .iter()
            .any(|r| path.join(r).exists())
            .then_some("node_modules"),
        ".build" => dir.join("Package.swift").exists().then_some("swift"),
        _ => has_cache_tag(&path.to_string_lossy()).then_some("cachedir"),
    }
}

/// The folders of the checkout at `root` that carry a proof. `skip_top` names folders of the checkout's top level that
/// another finder owns; `kinds` limits which kinds are found. Stops at the depth and folder limits.
pub fn find_deep(root: &str, skip_top: &[&str], not_in: &[String], kinds: &[&str]) -> Vec<Found> {
    let mut out = Vec::new();
    let mut seen = 0usize;
    walk(
        Path::new(root),
        0,
        skip_top,
        not_in,
        kinds,
        &mut seen,
        &mut out,
    );
    out
}

fn walk(
    dir: &Path,
    depth: usize,
    skip_top: &[&str],
    not_in: &[String],
    kinds: &[&str],
    seen: &mut usize,
    out: &mut Vec<Found>,
) {
    if depth > MAX_DEPTH || *seen >= MAX_DIRS {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        // A link is never followed or found: `file_type` does not follow it.
        if !e.file_type().is_ok_and(|t| t.is_dir()) || name == ".git" {
            continue;
        }
        *seen += 1;
        if depth == 0 && skip_top.contains(&name.as_str()) {
            continue;
        }
        if let Some(kind) = kind_of(dir, &name) {
            if kinds.contains(&kind) {
                out.push(Found {
                    path: dir.join(&name).to_string_lossy().to_string(),
                    name,
                    kind,
                });
            }
            continue; // nothing inside a found folder is found again
        }
        let sub = dir.join(&name);
        // Another worktree inside this checkout is read as its own.
        if not_in.iter().any(|p| Path::new(p) == sub) {
            continue;
        }
        walk(&sub, depth + 1, skip_top, not_in, kinds, seen, out);
    }
}

/// True when `dir` holds a Python environment: its config file, or an activate script beside a `site-packages` folder.
pub fn is_python_env(dir: &str) -> bool {
    let d = Path::new(dir);
    if d.join("pyvenv.cfg").exists() {
        return true;
    }
    if d.join("bin").join("activate").exists() {
        return true;
    }
    fs::read_dir(d.join("lib"))
        .map(|rd| {
            rd.flatten()
                .any(|e| e.path().join("site-packages").exists())
        })
        .unwrap_or(false)
}

/// What one walk of a found folder read.
#[derive(Debug, Clone, PartialEq)]
pub enum Walked {
    Unreadable,
    TooBig,
    /// Whether a git repository sits in it, and the newest change time of a file outside the tool caches (ms).
    Seen {
        repo: bool,
        newest: f64,
    },
}

fn mtime_ms(m: &fs::Metadata) -> f64 {
    m.mtime() as f64 * 1000.0 + m.mtime_nsec() as f64 / 1_000_000.0
}

/// Walks `dir` once (`readFolder`).
pub fn read_folder(dir: &str) -> Walked {
    let mut repo = false;
    let mut newest = 0f64;
    let mut count = 0usize;
    let mut stack = vec![(Path::new(dir).to_path_buf(), true)];
    while let Some((cur, top)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&cur) else {
            return Walked::Unreadable;
        };
        for e in rd {
            let Ok(e) = e else {
                return Walked::Unreadable;
            };
            count += 1;
            if count > MAX_ENTRIES {
                return Walked::TooBig;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if name == ".git" {
                repo = true;
            }
            if top && TOOL_CACHES.contains(&name.as_str()) {
                continue;
            }
            let Ok(m) = fs::symlink_metadata(e.path()) else {
                return Walked::Unreadable;
            };
            newest = newest.max(mtime_ms(&m));
            if m.is_dir() {
                stack.push((e.path(), false));
            }
        }
    }
    Walked::Seen { repo, newest }
}

/// The modification time (ms) of the install record in `dir`, or `None`. The newest when a manager wrote several.
pub fn install_time(dir: &str) -> Option<f64> {
    INSTALL_RECORDS
        .iter()
        .filter_map(|r| fs::symlink_metadata(Path::new(dir).join(r)).ok())
        .map(|m| mtime_ms(&m))
        .fold(None, |a: Option<f64>, t| Some(a.map_or(t, |x| x.max(t))))
}

/// The first of `files` whose text names the checkout path. Unreadable files name nothing.
pub fn setting_names(files: &[String], wt: &str) -> Option<String> {
    files
        .iter()
        .find(|f| fs::read_to_string(f).is_ok_and(|t| t.contains(wt)))
        .cloned()
}

/// The files a background job or a tool server is set up in: a launchd job, an agent setting, a tool-server list.
pub fn setting_files(home: Option<&str>, wt: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut dirs = vec![
        "/Library/LaunchAgents".to_string(),
        "/Library/LaunchDaemons".to_string(),
    ];
    if let Some(h) = home {
        out.push(format!("{h}/.claude.json"));
        out.push(format!("{h}/.claude/settings.json"));
        dirs.insert(0, format!("{h}/Library/LaunchAgents"));
    }
    out.push(format!("{wt}/.mcp.json"));
    out.push(format!("{wt}/.claude/settings.json"));
    out.push(format!("{wt}/.claude/settings.local.json"));
    for d in dirs {
        if let Ok(rd) = fs::read_dir(&d) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if n.ends_with(".plist") {
                    out.push(format!("{d}/{n}"));
                }
            }
        }
    }
    out
}
