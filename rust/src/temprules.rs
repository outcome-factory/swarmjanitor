//! The three temp-folder rules, ported from `src/temp-rules.mjs`, `src/rules/temp-entries.mjs`,
//! `src/rules/private-tmp-folders.mjs`, `src/rules/listed-run-folders.mjs` and the `temp` kind of `src/judge.mjs`:
//! their shared lister (`list_entries`), each rule's finder inputs, one walk of an entry (`walk_entry`) and the kind's
//! checks in the Node order (`judge_temp_entry`). The age and git answers are read by the caller, as for the board
//! folders. A state that cannot be read (a look nobody took, open files, processes, a walk that fails) keeps the entry.

use crate::packed::Packed;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::UNIX_EPOCH;

use crate::foldrules::{gone, keep};
use crate::judge::{backstop, Look};
use crate::liveness::within;
use crate::types::{GitAnswer, Verdict};

const HELD_OPEN: &str = "a process has it open or works inside";
const LIVE_CHILD: &str = "holds the folder of a running process";
const TOO_YOUNG: &str = "changed too recently";
const OTHER_USERS_FILE: &str = "holds a file of another user";
const SYSTEM_PROTECTS: &str = "the system protects it from removal";
/// The most unlisted entries one pass of temp-entries takes.
pub const PER_PASS: usize = 1000;

/// `TEMP_ROOT_RE` of the Mac platform: `/private/var/folders/xx/<name>/T`.
pub fn is_user_temp_root(p: &str) -> bool {
    let Some(rest) = p.strip_prefix("/private/var/folders/") else {
        return false;
    };
    let parts: Vec<&str> = rest.split('/').collect();
    parts.len() == 3 && parts[0].chars().count() == 2 && !parts[1].is_empty() && parts[2] == "T"
}

/// `SHARED_TEMP_RE` of the Mac platform: `/private/tmp`.
pub fn is_shared_temp_root(p: &str) -> bool {
    p == "/private/tmp"
}

/// Shared cache folders with a fixed name that a running program makes again at once (the Node compile cache): neither
/// temp rule takes one. Keep in step with `SHARED_CACHE_NAMES` in src/temp-rules.mjs.
pub const SHARED_CACHE_NAMES: [&str; 1] = ["node-compile-cache"];

/// The names a person lists as prefixes: split on ":", an empty one or one that names a path dropped.
pub fn prefix_list(text: &str) -> Vec<String> {
    text.split(':')
        .filter(|p| !p.is_empty() && !p.contains('/') && !p.contains('\\'))
        .map(str::to_string)
        .collect()
}

/// The absolute roots a person lists that are at least two levels below `home` (`runRoots`).
pub fn run_roots(text: &str, home: &str) -> Vec<String> {
    let home = norm_path(home);
    text.split(':')
        .filter(|p| p.starts_with('/'))
        .filter(|p| {
            Path::new(&norm_path(p))
                .strip_prefix(&home)
                .is_ok_and(|rel| rel.components().count() >= 2)
        })
        .map(str::to_string)
        .collect()
}

fn norm_path(p: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            n => parts.push(n),
        }
    }
    format!("/{}", parts.join("/"))
}

/// One entry of a temp folder, a candidate for the temp checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TempEntry {
    pub path: String,
    pub name: String,
    pub listed: bool,
    /// The spellings a process may name the folder by (macOS links `/var` to `/private/var`).
    pub root_forms: Vec<String>,
}

/// What `list_entries` is asked: the folder, the shape it must resolve to, whose it must be, and which entries to take.
pub struct ListSpec<'a> {
    pub root: &'a str,
    pub root_ok: &'a dyn Fn(&str) -> bool,
    pub own: bool,
    pub uid: u32,
    pub prefixes: &'a [String],
    pub unlisted: bool,
    pub folders: bool,
    pub skip: &'a [String],
}

/// The unlisted names one pass takes, in name order from `*next`; the pass after goes on where this one ended.
pub fn window(mut names: Vec<String>, per_pass: usize, next: &mut usize) -> Vec<String> {
    if per_pass == 0 || names.len() <= per_pass {
        return names;
    }
    names.sort();
    let from = *next % names.len();
    *next = from + per_pass;
    let end = (*next).min(names.len());
    let wrap = (*next).saturating_sub(names.len());
    let mut out = names[from..end].to_vec();
    out.extend_from_slice(&names[..wrap.min(names.len())]);
    out
}

/// The entries of the folder as candidates, listed ones first; none when the folder is not the one it must be.
pub fn list_entries(
    s: &ListSpec,
    take: &mut dyn FnMut(Vec<String>) -> Vec<String>,
) -> Vec<TempEntry> {
    list_entries_packed(s, &mut |rest| {
        take(rest.sorted().map(String::from).collect())
    })
}

/// The names in `names` (sorted) that a pass takes: as `window`, with no copy of the names as strings.
pub fn window_packed(names: &Packed, per_pass: usize, next: &mut usize) -> Vec<String> {
    let n = names.len();
    if per_pass == 0 || n <= per_pass {
        return names.sorted().map(String::from).collect();
    }
    let from = *next % n;
    *next = from + per_pass;
    let end = (*next).min(n);
    let wrap = (*next).saturating_sub(n);
    let mut out: Vec<String> = names
        .sorted()
        .skip(from)
        .take(end - from)
        .map(String::from)
        .collect();
    out.extend(names.sorted().take(wrap.min(n)).map(String::from));
    out
}

/// As `list_entries`, with the unlisted names held packed, not as a string each: a folder of 40,000 entries holds
/// about 2 MB for a moment, not the several copies of each name a `Vec<String>` sorted and split would.
pub fn list_entries_packed(
    s: &ListSpec,
    take: &mut dyn FnMut(&Packed) -> Vec<String>,
) -> Vec<TempEntry> {
    if s.root.is_empty() || (s.prefixes.is_empty() && !s.unlisted) {
        return Vec::new();
    }
    let Ok(real) = fs::canonicalize(s.root) else {
        return Vec::new();
    };
    let real_s = real.to_string_lossy().to_string();
    if !(s.root_ok)(&real_s) {
        return Vec::new();
    }
    if s.own && fs::symlink_metadata(&real).map(|m| m.uid()).ok() != Some(s.uid) {
        return Vec::new();
    }
    let Ok(rd) = fs::read_dir(&real) else {
        return Vec::new();
    };
    let mut names = Packed::default();
    for e in rd.flatten() {
        let n = e.file_name();
        let n = n.to_string_lossy();
        if !SHARED_CACHE_NAMES.contains(&&*n) {
            names.push(&n);
        }
    }
    names.sort();
    let mut forms = vec![real_s.clone()];
    if let Some(rest) = real_s.strip_prefix("/private") {
        if rest.starts_with("/var") || rest.starts_with("/tmp") {
            forms.push(rest.to_string());
        }
    }
    if !forms.contains(&s.root.to_string()) {
        forms.push(s.root.to_string());
    }
    let skipped: Vec<String> = s
        .skip
        .iter()
        .filter(|p| !p.is_empty())
        .map(|p| {
            fs::canonicalize(p).map_or_else(|_| norm_path(p), |c| c.to_string_lossy().to_string())
        })
        .collect();
    let is_listed = |n: &str| s.prefixes.iter().any(|p| n.starts_with(p.as_str()));
    let mut order: Vec<String> = Vec::new();
    if s.prefixes.is_empty() {
        if s.unlisted {
            order = take(&names);
        }
    } else {
        let mut rest = Packed::default();
        for n in names.sorted() {
            if is_listed(n) {
                order.push(n.to_string());
            } else {
                rest.push(n);
            }
        }
        rest.sort();
        if s.unlisted {
            order.extend(take(&rest));
        }
    }
    let mut found = Vec::new();
    for name in order {
        let path = format!("{}/{name}", real_s.trim_end_matches('/'));
        if skipped.iter().any(|p| within(p, &path)) {
            continue;
        }
        if s.folders {
            let ok = fs::symlink_metadata(&path)
                .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink() && m.uid() == s.uid);
            if !ok {
                continue;
            }
        }
        found.push(TempEntry {
            listed: is_listed(&name),
            path,
            name,
            root_forms: forms.clone(),
        });
    }
    found.sort_by_key(|e| !e.listed);
    found
}

/// What one walk of an entry saw: why it stays, or what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TempWalk {
    Keep(String),
    Free { is_dir: bool, has_git: bool },
}

/// One walk of an entry (`inspect`): nothing in it may have changed since `cutoff_ms`, belong to another user or sit on
/// another volume; no link is followed. A folder that cannot be read keeps the entry. `flagged` lists the paths a file
/// flag protects from removal.
pub fn walk_entry(path: &str, cutoff_ms: i64, uid: u32, flagged: &[String]) -> TempWalk {
    let Ok(top) = fs::symlink_metadata(path) else {
        return TempWalk::Keep("it could not be read".into());
    };
    if !top.is_dir() && !top.is_file() {
        return TempWalk::Keep("a link, socket or pipe".into());
    }
    if top.uid() != uid {
        return TempWalk::Keep("owned by another user".into());
    }
    let ms = |s: i64, n: i64| s * 1000 + n / 1_000_000;
    let mut has_git = false;
    // What keeps an entry: a change since the cutoff, another volume, another user. Asked of each file as it is met, so
    // only the folders still to be read are held, never the files of a big one.
    let check = |st: &fs::Metadata| -> Option<TempWalk> {
        let birth = st
            .created()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as i64);
        let changed = birth
            .max(ms(st.ctime(), st.ctime_nsec()))
            .max(ms(st.mtime(), st.mtime_nsec()));
        if changed >= cutoff_ms {
            crate::due::note(changed, cutoff_ms);
            return Some(TempWalk::Keep(TOO_YOUNG.into()));
        }
        if st.dev() != top.dev() {
            return Some(TempWalk::Keep("holds another volume".into()));
        }
        if st.uid() != uid {
            return Some(TempWalk::Keep(OTHER_USERS_FILE.into()));
        }
        None
    };
    // Each folder on the way down holds only its open listing: a folder of 100,000 entries is read one entry at a
    // time, never listed as paths and metadata.
    let mut open: Vec<(fs::ReadDir, u8)> = Vec::new();
    let mut entered = Some((Path::new(path).to_path_buf(), top.clone()));
    loop {
        if let Some((at, st)) = entered.take() {
            if let Some(keep) = check(&st) {
                return keep;
            }
            if st.is_dir() {
                let Ok(rd) = fs::read_dir(&at) else {
                    return TempWalk::Keep("a folder that could not be read".into());
                };
                open.push((rd, 0));
            }
        }
        let Some((rd, bare_parts)) = open.last_mut() else {
            break;
        };
        let Some(e) = rd.next() else {
            open.pop();
            continue;
        };
        let Ok(e) = e else { continue };
        let name = e.file_name();
        // A bare repository has no `.git`: its own parts name it, and it counts as a checkout.
        if name.eq_ignore_ascii_case(".git") {
            has_git = true;
        }
        for (bit, part) in ["HEAD", "objects", "refs"].iter().enumerate() {
            if name.eq_ignore_ascii_case(part) {
                *bare_parts |= 1 << bit;
            }
        }
        has_git |= *bare_parts == 0b111;
        let Ok(m) = fs::symlink_metadata(e.path()) else {
            return TempWalk::Keep("it could not be read".into());
        };
        entered = Some((e.path(), m));
    }
    if flagged.iter().any(|p| p == path) {
        return TempWalk::Keep(SYSTEM_PROTECTS.into());
    }
    TempWalk::Free {
        is_dir: top.is_dir(),
        has_git,
    }
}

/// What the owner readers said of an entry: why it stays, or whether its session is over (an unknown one waits for the
/// backstop).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TempAge {
    Keep(String),
    Over,
    Idle,
}

/// The cutoff an entry whose session is not proven over must be unchanged since.
pub fn cutoff_ms(age: &TempAge, look: &Look, path: &str) -> i64 {
    if *age == TempAge::Over {
        i64::MAX
    } else {
        backstop(look, path)
    }
}

const APP_NAME_STARTS: [&str; 8] = [
    ".", "com.", "org.", "net.", "io.", "notion.", "group.", "claude",
];

fn is_app_name(name: &str) -> bool {
    let n = name.to_lowercase();
    n == "homed" || n == "temporaryitems" || APP_NAME_STARTS.iter().any(|s| n.starts_with(s))
}

/// The temp checks in the Node order (`fromLook`, then the judge's `temp` kind), then the answer for `rule_name`.
/// `live_child` says the folder holds a `<pid>-*` child of a running process.
pub fn judge_temp_entry(
    rule_name: &str,
    e: &TempEntry,
    age: &TempAge,
    walk: &TempWalk,
    live_child: bool,
    git: GitAnswer,
    look: &Look,
) -> Verdict {
    if !look.read {
        return keep("the look could not be read, so the judge leaves the item alone");
    }
    let Some(open) = look.open_paths.as_ref() else {
        return keep("open files could not be checked");
    };
    if !e.listed && is_app_name(&e.name) {
        return keep("an app's own name");
    }
    if let TempAge::Keep(w) = age {
        return keep(w);
    }
    let (is_dir, has_git) = match walk {
        TempWalk::Keep(w) => return keep(w),
        TempWalk::Free { is_dir, has_git } => (*is_dir, *has_git),
    };
    let held = open.iter().any(|p| {
        e.root_forms.iter().any(|r| {
            p.strip_prefix(&format!("{r}/"))
                .is_some_and(|rest| rest.split('/').next() == Some(e.name.as_str()))
        })
    });
    // A process working inside has no open file to show it.
    let working = look.cwds.iter().flatten().any(|p| {
        e.root_forms.iter().any(|r| {
            p.strip_prefix(&format!("{r}/"))
                .is_some_and(|rest| rest.split('/').next() == Some(e.name.as_str()))
        })
    });
    if held || working {
        return keep(HELD_OPEN);
    }
    let Some(procs) = look.procs.as_ref() else {
        return keep("processes could not be checked");
    };
    let named = e.root_forms.iter().any(|r| {
        let at = format!("{r}/{}", e.name);
        procs.iter().any(|p| p.command.contains(&at))
    });
    if named {
        return keep("a live process names it");
    }
    if is_dir && live_child {
        return keep(LIVE_CHILD);
    }
    if has_git {
        match git {
            GitAnswer::Unknown => return keep("a git checkout that could not be checked"),
            GitAnswer::Dirty => return keep("a git checkout with local changes"),
            GitAnswer::Unpushed => {
                return keep(
                    "a git checkout with commits no remote that still exists holds, or git could not say",
                )
            }
            GitAnswer::Clean | GitAnswer::NotARepo => {}
        }
    }
    let lock = [".lock", ".pid"]
        .iter()
        .any(|end| e.name.to_lowercase().ends_with(end));
    if !is_dir && lock {
        return keep("a lock or process id file");
    }
    gone(rule_name)
}
