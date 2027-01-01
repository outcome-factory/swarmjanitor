//! The look of the Rust loop: the readers of the session folders, and the rest of what the judge is told (working
//! folders, open files, processes, git answer, file flags). `judge_folder` asks the judge about one folder with a real
//! owner. It only reads and starts nothing but the owner commands the user named; the verdict is logged, never acted on.
//!
//! Read from the settings folder (`lookconf`): the boards' runs, and the apps of the user's `rules.json` protected
//! list. The owner commands of the settings are run for each folder judged (`owners::command`, the one place a program
//! is started). Not read here: the scratch-folder number of an item. The git
//! answer cannot run git (no program is started): a folder with a `.git` entry in it or above it answers `Unknown`,
//! which keeps it, and only a folder with none answers `NotARepo`.

use crate::judge::{judge_asked, Look};
use crate::lookconf::{read_conf, LookConf};
use crate::owners::board::BoardOwner;
use crate::owners::desktop::{DesktopCache, DesktopOwner};
use crate::owners::headless::HeadlessOwner;
use crate::owners::transcripts::Transcripts;
use crate::owners::{Answer, Item as OwnerItem};
use crate::procread::LookReader;
use crate::types::{Folder, GitAnswer, Item, OwnerAnswer, ProcRef, Verdict};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::rc::Rc;

/// Where the session records are (`platform.appSessionsDir`, `historyDir`, `headlessSessionsDir`, the registry).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPaths {
    pub sessions_dir: String,
    pub registry: String,
    pub history_dir: String,
    pub headless_dir: String,
    pub home: String,
}

impl SessionPaths {
    /// The places on a Mac, under `home`.
    pub fn under(home: &str) -> SessionPaths {
        let app = format!("{home}/Library/Application Support/Claude");
        SessionPaths {
            sessions_dir: format!("{app}/claude-code-sessions"),
            registry: format!("{app}/git-worktrees.json"),
            history_dir: format!("{home}/.claude/projects"),
            headless_dir: format!("{home}/.claude/sessions"),
            home: home.to_string(),
        }
    }
}

/// `plain_roots`, each also as it resolves (`CLAUDE_CONFIG_DIR` may be named through a link).
pub fn never_reached_roots(home: &str, claude_config: Option<&str>) -> Vec<(String, String)> {
    let mut out = plain_roots(home, claude_config);
    let real: Vec<_> = out
        .iter()
        .filter_map(|(name, root)| {
            let real = std::fs::canonicalize(root).ok()?;
            let real = real.to_str()?;
            (real != root).then(|| (name.clone(), real.to_string()))
        })
        .collect();
    out.extend(real);
    out
}

/// The folders no rule reaches, as (name, root): `neverReachedRoots` of `src/protected.mjs`.
fn plain_roots(home: &str, claude_config: Option<&str>) -> Vec<(String, String)> {
    let lib = format!("{home}/Library");
    let mut out: Vec<(String, String)> = vec![
        ("Downloads".into(), format!("{home}/Downloads")),
        ("the Trash".into(), format!("{home}/.Trash")),
    ];
    for b in [
        "Google/Chrome",
        "Google/Chrome Beta",
        "Google/Chrome Canary",
        "Chromium",
        "BraveSoftware",
        "Microsoft Edge",
        "Arc",
        "Vivaldi",
        "Firefox",
        "zen",
    ] {
        out.push((
            "a browser profile".into(),
            format!("{lib}/Application Support/{b}"),
        ));
    }
    for p in [
        format!("{lib}/Safari"),
        format!("{lib}/Containers/com.apple.Safari"),
        format!("{lib}/Mozilla"),
    ] {
        out.push(("a browser profile".into(), p));
    }
    for p in [
        format!("{lib}/Application Support"),
        format!("{lib}/Containers"),
        format!("{lib}/Group Containers"),
        "/Library/Application Support".to_string(),
    ] {
        out.push(("app data".into(), p));
    }
    let mut configs = vec![format!("{home}/.claude")];
    if let Some(c) = claude_config.filter(|c| !c.is_empty()) {
        if !configs.iter().any(|x| x == c) {
            configs.push(c.to_string());
        }
    }
    for c in configs {
        for f in ["projects", "history.jsonl", "sessions"] {
            out.push(("Claude session history".into(), format!("{c}/{f}")));
        }
    }
    out
}

/// The owner readers of one look: the desktop app's records and the headless session files, asked in that order.
pub struct Owners {
    desktop: DesktopOwner,
    headless: HeadlessOwner,
    boards: Rc<BoardOwner>,
    /// The owner commands the user named; none starts nothing.
    commands: Vec<Vec<String>>,
    /// The reader that last said a folder's session is over: the folder's path, the reader and the session it named.
    named: Option<(String, String, String)>,
}

/// What stays between two looks: the readers' own caches.
#[derive(Default)]
pub struct Kept {
    desktop: DesktopCache,
    headless: HashMap<String, Option<String>>,
    /// The loop's own transcript reader, when it has one: every look asks it, so its kept folders and the file event
    /// stream carry from one look to the next. `None` builds a fresh reader for each look.
    transcripts: Option<Rc<RefCell<Transcripts>>>,
    /// What each process showed when it was last read, so the next look reads only the new and the due ones.
    procs: LookReader,
    /// The board readers' hashes with the stamp of each records file they were read from: a look whose files carry
    /// the same stamps asks the same readers again and reads no file.
    boards: Option<(Vec<String>, Rc<BoardOwner>)>,
}

impl Owners {
    /// `None` when a reader cannot read its records: the judge then keeps every folder. A board that cannot be read,
    /// is such a reader. An owner command that fails keeps only the folder it failed on.
    pub fn load(
        paths: &SessionPaths,
        kept: &mut Kept,
        alive: &dyn Fn(i32) -> bool,
        conf: &LookConf,
    ) -> Option<Owners> {
        let specs: Vec<(&str, &str, Option<&str>)> = conf
            .boards
            .iter()
            .map(|b| (b.db.as_str(), b.worktrees.as_str(), b.work.as_deref()))
            .collect();
        let key: Option<Vec<String>> = specs
            .iter()
            .map(|(db, wt, work)| {
                crate::owners::board::file_stamp(db).map(|s| format!("{db}|{wt}|{work:?}|{s}"))
            })
            .collect();
        let boards = match (&key, &kept.boards) {
            (Some(k), Some((was, owner))) if k == was => owner.clone(),
            _ => {
                kept.boards = None;
                let owner = Rc::new(BoardOwner::from_files(&specs).ok()?);
                if let Some(k) = key {
                    kept.boards = Some((k, owner.clone()));
                }
                owner
            }
        };
        let transcripts = match &kept.transcripts {
            Some(shared) => {
                shared.borrow_mut().end_look();
                shared.clone()
            }
            None => Rc::new(RefCell::new(Transcripts::new(&paths.history_dir, None))),
        };
        let registry = std::path::Path::new(&paths.registry)
            .exists()
            .then_some(paths.registry.as_str());
        let desktop = DesktopOwner::new(
            &paths.sessions_dir,
            registry,
            &mut kept.desktop,
            transcripts.clone(),
        )
        .ok()?;
        let headless =
            HeadlessOwner::new(&paths.headless_dir, &mut kept.headless, alive, transcripts).ok()?;
        Some(Owners {
            desktop,
            headless,
            boards,
            commands: conf.commands.clone(),
            named: None,
        })
    }

    /// The agent and session the last answer for `path` named, when a reader said its session is over.
    pub fn named_for(&self, path: &str) -> Option<(String, String)> {
        self.named
            .as_ref()
            .filter(|(p, _, _)| p == path)
            .map(|(_, agent, session)| (agent.clone(), session.clone()))
    }

    /// Whether a board's records name the folder, as a run or a ticket folder.
    pub fn board_names(&self, path: &str) -> bool {
        let item = OwnerItem {
            path: path.to_string(),
            ..OwnerItem::default()
        };
        !matches!(self.boards.ask(&item), Answer::NotMine)
    }

    /// `askOwners` of `src/judge.mjs`: one `no` is enough, else one `yes` is over, else no reader claims it.
    pub fn ask(&mut self, path: &str) -> OwnerAnswer {
        let item = OwnerItem {
            path: path.to_string(),
            ..OwnerItem::default()
        };
        self.ask_item(&item)
    }

    /// `ask` for an item that carries its session id or short scratch number (a session scratch folder).
    pub fn ask_item(&mut self, item: &OwnerItem) -> OwnerAnswer {
        let path = item.path.as_str();
        let item = item.clone();
        let mut over = false;
        self.named = None;
        let answers = [
            ("desktop", self.desktop.ask(&item)),
            ("headless", self.headless.ask(&item)),
            ("board", self.boards.ask(&item)),
        ];
        for (reader, a) in answers {
            match a {
                Answer::No(why) => {
                    // A reader that says the session is live still names its agent and session for the status views.
                    let session = item.id.clone().unwrap_or_default();
                    self.named = Some((path.to_string(), reader.to_string(), session));
                    return OwnerAnswer::Mine { who: why };
                }
                Answer::Yes(_) => {
                    over = true;
                    // The first reader that says the session is over names the agent and its session (`verdict.agent`).
                    if self.named.is_none() {
                        let session = item.id.clone().unwrap_or_default();
                        self.named = Some((path.to_string(), reader.to_string(), session));
                    }
                }
                Answer::NotMine => {}
            }
        }
        // The user's commands come after the readers: a `no` or a failure keeps the folder, a `yes` makes it over.
        match crate::owners::command::owner_of_programs(&self.commands, path, None) {
            OwnerAnswer::Over { .. } => over = true,
            OwnerAnswer::NotMine => {}
            keep => return keep,
        }
        if over {
            OwnerAnswer::Over {
                who: "its session".to_string(),
            }
        } else {
            OwnerAnswer::NotMine
        }
    }
}

// ── processes, working folders, open files ──────────────────────────────────

/// `proc_vnodepathinfo`: the current folder's path starts after its 152-byte `vnode_info`, 1024 bytes long.
const CWD_AT: usize = 152;
const PATH_LEN: usize = 1024;
/// `PROC_PIDVNODEPATHINFO` and the size of `proc_vnodepathinfo` (two `vnode_info_path` of 1176 bytes).
const PIDVNODEPATHINFO: i32 = 9;
const VNODEPATHINFO_SIZE: usize = 2352;
/// `PROC_PIDLISTFDS`, and the entry of `proc_fdinfo` (fd, type) with the type of a vnode.
const PIDLISTFDS: i32 = 1;
const FDINFO_SIZE: usize = 8;
const FDTYPE_VNODE: u32 = 1;
/// `vnode_fdinfowithpath`: a 24-byte `proc_fileinfo`, a 152-byte `vnode_info`, then the path.
const FD_PATH_AT: usize = 24 + 152;
const FD_PATH_SIZE: usize = FD_PATH_AT + PATH_LEN;

fn c_str(b: &[u8]) -> Option<String> {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    (end > 0).then(|| String::from_utf8_lossy(&b[..end]).into_owned())
}

/// The current folder in a `proc_vnodepathinfo` answer.
pub fn parse_cwd(buf: &[u8]) -> Option<String> {
    c_str(buf.get(CWD_AT..CWD_AT + PATH_LEN)?)
}

/// The descriptors of vnodes (files and folders) in a `PROC_PIDLISTFDS` answer.
pub fn parse_vnode_fds(buf: &[u8]) -> Vec<i32> {
    buf.as_chunks::<FDINFO_SIZE>()
        .0
        .iter()
        .filter_map(|c| {
            let fd = i32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            let kind = u32::from_le_bytes([c[4], c[5], c[6], c[7]]);
            (kind == FDTYPE_VNODE).then_some(fd)
        })
        .collect()
}

/// The path in a `PROC_PIDFDVNODEPATHINFO` answer.
pub fn parse_fd_path(buf: &[u8]) -> Option<String> {
    c_str(buf.get(FD_PATH_AT..FD_PATH_AT + PATH_LEN)?)
}

/// What the kernel gives of every process, in the shape the judge reads.
#[derive(Debug, Default)]
pub struct Processes {
    pub procs: Option<Vec<ProcRef>>,
    pub cwds: Option<Vec<String>>,
    pub open_paths: Option<Vec<String>>,
    /// A process of this user could not be read: it may be inside any folder.
    pub unreadable_may_be_in: bool,
}

/// The working folder of one process: `None` when the kernel refuses, an empty text when it names none.
fn read_cwd(pid: i32) -> Option<String> {
    ended_is_empty(read_cwd_raw(pid), pid, &crate::sys::process_gone)
}

/// A read that failed because the process ended after the list was taken (error 3, `ESRCH`) shows nothing: the
/// process is in no folder. Any other failure stays `None`, and the judge keeps every folder.
fn ended_is_empty<T: Default>(got: Option<T>, pid: i32, gone: &dyn Fn(i32) -> bool) -> Option<T> {
    got.or_else(|| gone(pid).then(T::default))
}

fn read_cwd_raw(pid: i32) -> Option<String> {
    let info = crate::sys::proc_info(pid, PIDVNODEPATHINFO, 0, VNODEPATHINFO_SIZE)?;
    Some(parse_cwd(&info).unwrap_or_default())
}

/// The paths of the open files of one process: `None` when the kernel refuses.
fn read_open_files(pid: i32) -> Option<Vec<String>> {
    ended_is_empty(read_open_files_raw(pid), pid, &crate::sys::process_gone)
}

fn read_open_files_raw(pid: i32) -> Option<Vec<String>> {
    let fds = crate::sys::proc_info(pid, PIDLISTFDS, 0, 0)?;
    Some(
        parse_vnode_fds(&fds)
            .into_iter()
            .filter_map(|fd| {
                crate::sys::proc_fd_path_info(pid, fd, FD_PATH_SIZE)
                    .as_deref()
                    .and_then(parse_fd_path)
            })
            .collect(),
    )
}

/// Reads the processes, their working folders and their open files. Other users' processes cannot be read by this
/// user: only the ones of `uid` count as unreadable when they fail. `reader` keeps what each process showed: a process
/// it has not met is read at once, a known one only in its turn in the rotation (`procread::ROTATE`), so a steady
/// re-read costs a small part of the first full read.
pub fn read_processes(uid: u32, reader: &mut LookReader) -> Processes {
    let mut table = crate::readings::processes_where(&|_| true);
    if table.is_empty() {
        return Processes::default();
    }
    // Full command lines of this user's processes: the protected entries and the home folder are matched in them.
    // A command line is read once for each process the reader meets, never again.
    reader.apply_commands(&mut table, uid, &|pid| {
        crate::sys::kern_procargs(pid)
            .as_deref()
            .and_then(crate::readings::parse_procargs)
    });
    reader.refresh(&table, uid, &read_cwd, &read_open_files);
    reader.ensure_files(&read_open_files);
    let got = reader.gathered();
    Processes {
        procs: Some(
            table
                .into_iter()
                .map(|p| ProcRef {
                    pid: p.pid,
                    ppid: p.ppid,
                    uid: p.uid,
                    command: p.command,
                    started_ms: p.started_ms,
                })
                .collect(),
        ),
        cwds: Some(got.cwds),
        open_paths: Some(got.open_paths),
        unreadable_may_be_in: got.unreadable,
    }
}

// ── git, file flags ─────────────────────────────────────────────────────────

thread_local! {
    static SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn count_scan() {
    SCANS.with(|c| c.set(c.get() + 1));
}

/// How many folder scans (`git_of_folder`, `flagged_in`) this thread has started: what a test reads to show that a
/// folder kept by an early question was never scanned.
pub fn scans_on_this_thread() -> usize {
    SCANS.with(|c| c.get())
}

/// What `scan_tree` hands each entry to: the folder, the name, whether it is a folder, and its flags; `true` stops.
type Seen<'a> = dyn FnMut(&std::path::Path, &[u8], bool, u32) -> bool + 'a;

/// Reads every entry of the folder `root` and of every folder inside it, however many or deep, depth first, until `each`
/// says to stop. Only the names of the folders still
/// to be read are held, in one buffer, never their paths or the files. `false` when a folder cannot be read whole.
fn scan_tree(root: &str, flags: bool, each: &mut Seen) -> bool {
    let mut dir = std::path::PathBuf::from(root);
    // The names still to be read, each ended by a 0, and for each open level where its names begin.
    let mut names: Vec<u8> = Vec::new();
    let mut levels: Vec<usize> = Vec::new();
    loop {
        let start = names.len();
        let mut stop = false;
        let ok = crate::sys::each_entry(&dir, flags, &mut |name, is_dir, flags| {
            stop = stop || each(&dir, name, is_dir, flags);
            if is_dir {
                names.extend_from_slice(name);
                names.push(0);
            }
        });
        if !ok {
            return false;
        }
        if stop {
            return true;
        }
        levels.push(start);
        // The next folder: the last name of the deepest level that has one left.
        loop {
            let Some(&from) = levels.last() else {
                return true;
            };
            if names.len() > from {
                break;
            }
            levels.pop();
            if levels.is_empty() {
                return true;
            }
            dir.pop();
        }
        let from = levels[levels.len() - 1];
        let end = names.len() - 1;
        let at = names[from..end]
            .iter()
            .rposition(|&b| b == 0)
            .map_or(from, |z| from + z + 1);
        dir.push(std::ffi::OsStr::from_bytes(&names[at..end]));
        names.truncate(at);
    }
}

/// What git says of `path` with no program started: `NotARepo` only when neither the folder, nor anything inside it,
/// nor a folder above it holds a `.git` entry, and the scan was whole. Else `Unknown`, which keeps.
pub fn git_of_folder(path: &str) -> GitAnswer {
    count_scan();
    let mut up = std::path::Path::new(path);
    loop {
        if up.join(".git").symlink_metadata().is_ok() {
            return GitAnswer::Unknown;
        }
        match up.parent() {
            Some(p) => up = p,
            None => break,
        }
    }
    let mut found = false;
    let whole = scan_tree(path, false, &mut |_, name, _, _| {
        found = name == b".git";
        found
    });
    if whole && !found {
        GitAnswer::NotARepo
    } else {
        GitAnswer::Unknown
    }
}

/// `uchg`, `uappnd` (user) and `schg`, `sappnd` (system) file flags: each forbids removal. `sunlnk` has no value
/// on a Mac the standard library names, so it is read as bit `0x00100000`.
const NO_REMOVE_FLAGS: u32 = 0x2 | 0x4 | 0x2_0000 | 0x4_0000 | 0x10_0000;

/// True when `flags` forbid removal.
pub fn forbids_removal(flags: u32) -> bool {
    flags & NO_REMOVE_FLAGS != 0
}

#[cfg(target_os = "macos")]
fn flags_of(m: &fs::Metadata) -> u32 {
    use std::os::macos::fs::MetadataExt;
    m.st_flags()
}

#[cfg(not(target_os = "macos"))]
fn flags_of(_m: &fs::Metadata) -> u32 {
    0
}

/// The paths inside `path` (itself included) under a flag that forbids removal. A scan that cannot finish names
/// `path` itself, which keeps the folder.
pub fn flagged_in(path: &str) -> Vec<String> {
    count_scan();
    let mut out = Vec::new();
    let Ok(m) = std::path::Path::new(path).symlink_metadata() else {
        return vec![path.to_string()];
    };
    if forbids_removal(flags_of(&m)) {
        out.push(path.to_string());
    }
    if !m.is_dir() {
        return out;
    }
    let whole = scan_tree(path, true, &mut |dir, name, _, flags| {
        if forbids_removal(flags) {
            let child = dir.join(std::ffi::OsStr::from_bytes(name));
            out.push(child.to_string_lossy().into_owned());
        }
        false
    });
    if !whole {
        return vec![path.to_string()];
    }
    out
}

// ── the look and the judge ──────────────────────────────────────────────────

/// One look at the machine, taken once for the folders of one walk.
pub struct Taken {
    pub look: Look,
    owners: Option<Owners>,
    /// The user's own protected entries, joined again to each new reading of the processes.
    own: Option<Vec<String>>,
    /// Set while the processes are not read yet (see `take_owners_look`): the user's own protected entries, which the
    /// shipped ones read from the process list are joined to once it is read.
    pending: Option<Option<Vec<String>>>,
}

impl Taken {
    /// True while the look holds no process reading.
    pub fn procs_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether the process list can be read, as the print of the look needs to know: the answer of the reading once it
    /// is taken, else the one size call that lists the ids.
    pub fn procs_readable(&self) -> bool {
        if self.pending.is_some() {
            crate::sys::proc_list_readable()
        } else {
            self.look.procs.is_some()
        }
    }

    /// Reads the processes a question about a folder needs (their working folders and open files) into the look, once.
    /// Nothing is read until the first folder is asked, so a walk whose candidates are all answered from the cache
    /// reads no process at all.
    pub fn read_procs(&mut self, uid: u32, kept: &mut Kept) {
        let Some(own) = self.pending.take() else {
            return;
        };
        let p = read_processes(uid, &mut kept.procs);
        self.take_processes(&own, p);
    }

    fn take_processes(&mut self, own: &Option<Vec<String>>, p: Processes) {
        self.look.protected = joined_protected(own, &p.procs, &self.look.home);
        self.look.cwds = p.cwds;
        self.look.open_paths = p.open_paths;
        self.look.unreadable_may_be_in = p.unreadable_may_be_in;
        self.look.procs = p.procs;
    }

    /// Reads the processes, working folders, command lines and open files again, all of them: nothing kept from an
    /// earlier read answers, so a process that moved in since is seen.
    fn read_again(&mut self, uid: u32) {
        self.pending = None;
        let mut p = read_processes(uid, &mut LookReader::default());
        full_lines(p.procs.iter_mut().flatten(), uid);
        let own = self.own.take();
        self.take_processes(&own, p);
        self.own = own;
    }
}

/// Puts the whole command line on each process of `uid`, read through one buffer.
fn full_lines<'a>(procs: impl Iterator<Item = &'a mut ProcRef>, uid: u32) {
    let mut buf = Vec::new();
    for p in procs.filter(|p| p.uid == uid) {
        if crate::sys::kern_procargs_into(p.pid, &mut buf) {
            if let Some(line) = crate::readings::parse_procargs(&buf) {
                p.command = line;
            }
        }
    }
}

/// The user's own protected entries with the shipped ones read from the real process list; the user's own alone when
/// the list cannot be read.
fn joined_protected(
    own: &Option<Vec<String>>,
    procs: &Option<Vec<ProcRef>>,
    home: &Option<String>,
) -> Option<Vec<String>> {
    match (own, procs) {
        (Some(own), Some(procs)) => {
            let mut all = own.clone();
            for c in crate::protect::protected_commands(procs, home.as_deref().unwrap_or("")) {
                if !all.contains(&c) {
                    all.push(c);
                }
            }
            Some(all)
        }
        // With no process list the judge keeps every item anyway, so the user's own entries stand alone.
        (own, None) => own.clone(),
        _ => None,
    }
}

/// Takes the look with no settings (no board, no owner command, an empty protected list).
pub fn take_look(
    paths: &SessionPaths,
    kept: &mut Kept,
    now_ms: i64,
    boot_ms: i64,
    uid: u32,
    claude_config: Option<&str>,
) -> Taken {
    let conf = LookConf {
        protected: Some(Vec::new()),
        ..LookConf::default()
    };
    take_look_with(paths, kept, now_ms, boot_ms, uid, claude_config, &conf)
}

/// The temp folders as they resolve: the user's, `/private/tmp` and Claude's scratch root (`lowTempRoots` of
/// `src/judge.mjs`). Low space shortens the idle time only inside them.
pub fn temp_places() -> Vec<String> {
    let user = crate::sys::user_temp_dir();
    [user, Some("/tmp".into()), Some(crate::run::scratch_root())]
        .into_iter()
        .flatten()
        .filter_map(|p| std::fs::canonicalize(p).ok())
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

/// Takes the look: the clock, the processes, the session readers, the boards, the protected list and the folders no
/// rule reaches.
pub fn take_look_with(
    paths: &SessionPaths,
    kept: &mut Kept,
    now_ms: i64,
    boot_ms: i64,
    uid: u32,
    claude_config: Option<&str>,
    conf: &LookConf,
) -> Taken {
    let p = read_processes(uid, &mut kept.procs);
    let alive: HashSet<i32> = p.procs.iter().flatten().map(|r| r.pid).collect();
    let owners = Owners::load(paths, kept, &|pid| alive.contains(&pid), conf);
    let protected = joined_protected(&conf.protected, &p.procs, &Some(paths.home.clone()));
    Taken {
        look: Look {
            read: true,
            now_ms,
            boot_ms,
            idle_days: crate::judge::DEFAULT_IDLE_DAYS,
            low_space: false,
            temp_roots: temp_places(),
            idle_set: false,
            user_id: uid,
            owners_readable: owners.is_some(),
            cwds: p.cwds,
            open_paths: p.open_paths,
            unreadable_may_be_in: p.unreadable_may_be_in,
            procs: p.procs,
            protected,
            home: Some(paths.home.clone()),
            never_reached: never_reached_roots(&paths.home, claude_config),
            system_flagged: Vec::new(),
            scan_when_asked: true,
            marks: Default::default(),
        },
        owners,
        own: conf.protected.clone(),
        pending: None,
    }
}

/// As `take_look_with`, but no process is read: the look holds the clock, the owners and the settings, and
/// `Taken::read_procs` adds the processes when a folder is first asked. Whether an owner reader is alive is asked of the
/// kernel for the one pid it names, not read from a process list.
pub fn take_owners_look(
    paths: &SessionPaths,
    kept: &mut Kept,
    now_ms: i64,
    boot_ms: i64,
    uid: u32,
    claude_config: Option<&str>,
    conf: &LookConf,
) -> Taken {
    let owners = Owners::load(paths, kept, &|pid| !crate::sys::process_gone(pid), conf);
    Taken {
        look: Look {
            read: true,
            now_ms,
            boot_ms,
            idle_days: crate::judge::DEFAULT_IDLE_DAYS,
            low_space: false,
            temp_roots: temp_places(),
            user_id: uid,
            owners_readable: owners.is_some(),
            home: Some(paths.home.clone()),
            never_reached: never_reached_roots(&paths.home, claude_config),
            scan_when_asked: true,
            ..Look::default()
        },
        owners,
        own: conf.protected.clone(),
        pending: Some(conf.protected.clone()),
    }
}

/// What changes when the folder at `path` is replaced or changed: its times and inode, in the order `folderPrint` of
/// `src/rules.mjs` writes them (`mtimeMs:ctimeMs:ino`), the print the cache holds for every folder the Node walk
/// judged; `None` when it cannot be read or is no folder.
pub fn folder_print(path: &str) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(path).ok()?;
    if !m.is_dir() {
        return None;
    }
    Some(print_text(
        (m.mtime(), m.mtime_nsec()),
        (m.ctime(), m.ctime_nsec()),
        m.ino(),
    ))
}

/// The print as text, as JavaScript writes it: the times in milliseconds as a number with a fraction, and the inode as
/// a number too, so one above 2^53 (an APFS volume's own folders) loses its last digits as Node's `st.ino` does, and
/// no longer matches the print the cache holds.
pub fn print_text(mtime: (i64, i64), ctime: (i64, i64), ino: u64) -> String {
    let ms = |(s, ns): (i64, i64)| s as f64 * 1000.0 + ns as f64 / 1e6;
    format!("{}:{}:{}", ms(mtime), ms(ctime), ino as f64)
}

/// The verdict of the judge for the folder at `path`, with a real owner read from the session folders.
pub fn judge_folder(taken: &mut Taken, path: &str) -> Verdict {
    judge_folder_asked(taken, path).0
}

/// As `judge_folder`, with the number of the question that decided it (what the cache records beside a keep).
pub fn judge_folder_asked(taken: &mut Taken, path: &str) -> (Verdict, u8) {
    let owner = taken
        .owners
        .as_mut()
        .map_or(OwnerAnswer::Unknown, |o| o.ask(path));
    // The git answer and the file flags are read by the judge at the question that needs them (`Look::scan_when_asked`),
    // so a folder kept by an earlier question costs neither scan.
    let folder = Folder {
        path: path.to_string(),
        ..Folder::default()
    };
    judge_asked(
        &Item::Folder(folder, owner, GitAnswer::Unknown),
        &taken.look,
    )
}

/// The verdict of the `plain-copies` rule for the folder at `path`, a copy of the known repository `repo`: the owner is
/// asked for the path, and the plain-copy judge asks that repository's git only when every cheaper question has passed.
pub fn judge_plain_asked(
    taken: &mut Taken,
    path: &str,
    git: &dyn crate::plaincopy::GitSource,
) -> (Verdict, u8) {
    let owner = taken
        .owners
        .as_mut()
        .map_or(OwnerAnswer::Unknown, |o| o.ask(path));
    let out = crate::plaincopy::judge_plain_copy(path, &owner, &taken.look, git);
    (out.verdict, out.question)
}

/// A session scratch folder as its owner readers are asked about it.
fn scratch_item(path: &str) -> OwnerItem {
    let p = std::path::Path::new(path);
    let name = p.file_name().map(|n| n.to_string_lossy().to_string());
    let group = p
        .parent()
        .and_then(|g| g.file_name())
        .map(|n| n.to_string_lossy().to_string());
    OwnerItem {
        path: path.to_string(),
        id: name.clone(),
        short_scratch: if group.as_deref() == Some("s") {
            name
        } else {
            None
        },
        ..OwnerItem::default()
    }
}

/// The verdict of the `session-scratch` rule for the folder at `path`: its owner is asked with the folder's name as the
/// session id (and as the short scratch number inside the `s` group), as `scratchCandidates` names them.
pub fn judge_scratch_asked(taken: &mut Taken, path: &str) -> (Verdict, u8) {
    let item = scratch_item(path);
    let owner = taken
        .owners
        .as_mut()
        .map_or(OwnerAnswer::Unknown, |o| o.ask_item(&item));
    crate::copyrules::judge_scratch(path, &owner, &taken.look)
}

/// The verdict of the `temp-entries` and `private-tmp-folders` rules for the entry at `path`: the owner readers say
/// whether its session is over, one walk of the entry says what it holds, and the temp checks answer in the Node order.
/// An entry that holds a git checkout is kept (git is not asked for a temp entry here).
pub fn judge_temp_asked(taken: &mut Taken, path: &str, rule: &str) -> (Verdict, u8) {
    use crate::temprules::{judge_temp_entry, walk_entry, TempAge, TempEntry, TempWalk};
    let p = std::path::Path::new(path);
    let (Some(root), Some(name)) = (
        p.parent().map(|r| r.to_string_lossy().into_owned()),
        p.file_name().map(|n| n.to_string_lossy().into_owned()),
    ) else {
        return (Verdict::keep("it could not be read"), 0);
    };
    let mut forms = vec![root.clone()];
    if let Some(rest) = root.strip_prefix("/private") {
        if rest.starts_with("/var") || rest.starts_with("/tmp") {
            forms.push(rest.to_string());
        }
    }
    let entry = TempEntry {
        path: path.to_string(),
        name,
        listed: false,
        root_forms: forms,
    };
    let age = match taken.owners.as_mut().map(|o| o.ask(path)) {
        None | Some(OwnerAnswer::Unknown) => TempAge::Keep("session records unreadable".into()),
        Some(OwnerAnswer::Mine { who }) => TempAge::Keep(format!("its owner is alive: {who}")),
        Some(OwnerAnswer::Over { .. }) => TempAge::Over,
        Some(OwnerAnswer::NotMine) => TempAge::Idle,
    };
    // A session that is over lets an entry go at once, but not while something in it changed in the last 10 minutes.
    let cutoff = match age {
        TempAge::Over => taken.look.now_ms - 600_000,
        _ => crate::temprules::cutoff_ms(&age, &taken.look, path),
    };
    let mut walk = walk_entry(path, cutoff, taken.look.user_id, &[]);
    // The file flags are read last, only for an entry that may go.
    if matches!(walk, TempWalk::Free { .. }) && !flagged_in(path).is_empty() {
        walk = walk_entry(path, cutoff, taken.look.user_id, &[path.to_string()]);
    }
    let live_child = fs::read_dir(path).is_ok_and(|rd| {
        rd.flatten().any(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            let digits: String = n.chars().take_while(char::is_ascii_digit).collect();
            let rest = &n[digits.len()..];
            rest.len() > 1
                && rest.starts_with('-')
                && digits
                    .parse::<i32>()
                    .is_ok_and(|pid| !crate::sys::process_gone(pid))
        })
    });
    let git = match walk {
        TempWalk::Free { has_git: true, .. } => GitAnswer::Unknown,
        _ => GitAnswer::NotARepo,
    };
    let v = judge_temp_entry(rule, &entry, &age, &walk, live_child, git, &taken.look);
    (crate::rulejudge::gate_folder(rule, v), 0)
}

/// The judge of the loop: one look for each walk, then a verdict for each folder asked.
pub struct Judging {
    paths: SessionPaths,
    claude_config: Option<String>,
    uid: u32,
    /// The settings folder, read again at each look.
    dir: Option<std::path::PathBuf>,
    kept: Kept,
    taken: Option<Taken>,
    /// The look was taken for its print: the next `begin` keeps it.
    fresh: bool,
    /// The plain copies of this walk, by path, each with the known repository it copies.
    plain: HashMap<String, String>,
    /// The keys of `plain`, sorted, so "does a copy sit inside this folder" is one search, not one look at each copy.
    plain_sorted: Vec<String>,
    /// The maps of the copies' repositories, built when a copy is first asked and dropped at the next walk.
    plain_git: crate::gitcli::PlainGit,
    /// When the Mac started, in ms; 0 when the kernel does not say. The backstop is the later of this and the idle days.
    boot_ms: i64,
    /// A test's answer for the process list: no process runs and none is unreadable (Linux cannot read processes).
    no_processes: bool,
    /// The items of the rules the walk does not list on its own.
    extras: crate::extrarules::Extras,
    /// Whether this judge finds the extra items at all (the engine's loop does).
    with_extras: bool,
    /// The disk is under the low mark, as read when the extra items were found.
    low: bool,
    /// Claude's scratch root, as it resolves: its own folders are group folders, never items.
    scratch_root: Option<String>,
    /// The folders that hold items with rules of their own, as they resolve: the temp places and the boards' folders.
    held: Vec<String>,
    /// The temp places, each with the temp rule whose idle days hold inside it; the narrower place first.
    places: Vec<(String, &'static str)>,
    /// A test's answer for the low mark, in place of the disk's.
    low_planted: Option<bool>,
    /// A test's clock: this much later than the real one.
    ahead_ms: i64,
    /// When the processes were last read again for a removal.
    fresh_at: Option<std::time::Instant>,
    /// The `idleDays` mark of each rule that has one, as `rules.json` left them at this walk's look.
    idle_marks: HashMap<String, i64>,
    /// The rules whose `idleDays` the user set in `rules.json`: low space never shortens it.
    idle_set: std::collections::HashSet<String>,
}

impl Judging {
    pub fn new(
        paths: SessionPaths,
        claude_config: Option<String>,
        uid: u32,
        dir: Option<std::path::PathBuf>,
    ) -> Judging {
        Judging {
            paths,
            claude_config,
            uid,
            dir,
            kept: Kept::default(),
            taken: None,
            fresh: false,
            plain: HashMap::new(),
            plain_sorted: Vec::new(),
            plain_git: Default::default(),
            boot_ms: crate::sys::boot_ms().unwrap_or(0),
            no_processes: false,
            extras: Default::default(),
            low: false,
            low_planted: None,
            ahead_ms: 0,
            fresh_at: None,
            idle_marks: HashMap::new(),
            idle_set: Default::default(),
            held: Vec::new(),
            places: Vec::new(),
            scratch_root: std::fs::canonicalize(crate::run::scratch_root())
                .ok()
                .map(|p| p.to_string_lossy().into_owned()),
            with_extras: false,
        }
    }

    /// Plants an empty, readable process list in each look, for a test on a machine that cannot read processes.
    pub fn with_no_processes(mut self) -> Judging {
        self.no_processes = true;
        self
    }

    /// Says whether space is low, for a test, in place of the disk's own answer.
    pub fn with_low_space(mut self, low: bool) -> Judging {
        self.low_planted = Some(low);
        self
    }

    /// Takes `root` for Claude's scratch root, for a test.
    pub fn with_scratch_root(mut self, root: &str) -> Judging {
        self.scratch_root = Some(root.to_string());
        self
    }

    /// Takes each look this much later than the real clock (a test makes a new folder old so).
    pub fn with_clock_ahead_ms(mut self, ahead_ms: i64) -> Judging {
        self.ahead_ms = ahead_ms;
        self
    }

    /// Also finds and judges the items of the rules the walk does not list on its own.
    pub fn with_extras(mut self) -> Judging {
        self.with_extras = true;
        self
    }

    /// Sets the boot time the look is taken with (a test plants one; the loop reads the kernel's).
    pub fn with_boot_ms(mut self, boot_ms: i64) -> Judging {
        self.boot_ms = boot_ms;
        self
    }

    /// Makes every look ask the loop's transcript reader, so a running engine reads the history folders once and
    /// afterwards only the ones the event stream names.
    pub fn with_transcripts(mut self, transcripts: Rc<RefCell<Transcripts>>) -> Judging {
        self.kept.transcripts = Some(transcripts);
        self
    }

    /// Feeds the desktop records reader from the file event stream that watches `watched`: a look then reads a record
    /// again only when the stream names it.
    pub fn with_record_events(mut self, watched: Vec<String>) -> Judging {
        self.kept.desktop.attach_events(watched);
        self
    }

    /// Takes the look with `take` (the whole look, or the one that leaves the processes unread), unless the print of
    /// this walk took it just before.
    fn begin_with(
        &mut self,
        take: fn(&SessionPaths, &mut Kept, i64, i64, u32, Option<&str>, &LookConf) -> Taken,
    ) {
        if std::mem::take(&mut self.fresh) {
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
            + self.ahead_ms;
        // The backstop is the later of the last restart and the idle days, as in Node: a folder unchanged since the
        // restart may go. A boot time left at 0 kept every folder that changed within the idle days.
        let conf = match self.dir.as_deref() {
            Some(dir) => read_conf(dir),
            None => LookConf {
                protected: Some(Vec::new()),
                ..LookConf::default()
            },
        };
        // The shipped protected list (`src/facts.json`) comes before the user's own.
        let shipped = crate::lookconf::with_shipped(conf.protected.clone(), crate::lookconf::FACTS);
        let conf = LookConf {
            protected: shipped,
            ..conf
        };
        self.fresh_at = None;
        let user = self.dir.as_deref().and_then(|d| {
            crate::lookconf::read_json(&d.join("rules.json"))
                .ok()
                .flatten()
        });
        self.idle_set = crate::rulejudge::rules()
            .iter()
            .filter(|r| {
                user.as_ref()
                    .and_then(|u| u.get(&r.name)?.get("marks")?.get("idleDays"))
                    .and_then(crate::json::Json::as_f64)
                    .is_some()
            })
            .map(|r| r.name.clone())
            .collect();
        let real = |p: &str| {
            std::fs::canonicalize(p)
                .map_or_else(|_| p.to_string(), |c| c.to_string_lossy().into_owned())
        };
        let boards = self
            .dir
            .as_deref()
            .map(|d| read_conf(d).boards)
            .unwrap_or_default();
        self.held = temp_places();
        self.held.extend(
            boards
                .iter()
                .flat_map(|b| std::iter::once(&b.worktrees).chain(b.work.iter()))
                .map(|p| real(p)),
        );
        self.places = [
            (self.scratch_root.clone(), "session-scratch"),
            (
                crate::sys::user_temp_dir().map(|p| real(&p)),
                "temp-entries",
            ),
            (Some(real("/tmp")), "private-tmp-folders"),
        ]
        .into_iter()
        .filter_map(|(root, rule)| Some((root?, rule)))
        .collect();
        self.idle_marks = crate::rules::folder_entries(user.as_ref())
            .0
            .iter()
            .filter_map(|e| {
                let days = e.marks.as_ref()?.get("idleDays")?.as_int()?;
                Some((e.name.clone(), days))
            })
            .collect();
        self.taken = Some(take(
            &self.paths,
            &mut self.kept,
            now,
            self.boot_ms,
            self.uid,
            self.claude_config.as_deref(),
            &conf,
        ));
        // Under the low mark a folder in a temp folder takes the low-space idle time, as in Node.
        if let Some(t) = self.taken.as_mut() {
            t.look.low_space = self.low_planted.unwrap_or_else(crate::sys::disk_is_low);
        }
    }

    /// Reads the processes into the look when a folder is about to be asked and they are not read yet.
    fn read_procs(&mut self) {
        if let Some(t) = self.taken.as_mut() {
            t.read_procs(self.uid, &mut self.kept);
            if self.no_processes {
                t.look.procs = Some(Vec::new());
                t.look.cwds = Some(Default::default());
                t.look.open_paths = Some(Default::default());
                t.look.unreadable_may_be_in = false;
            }
        }
    }
}

impl crate::index::Facts for Judging {
    fn now_ms(&self) -> i64 {
        crate::log::now_ms() + self.ahead_ms
    }

    fn context(&mut self) -> u64 {
        let file = |name: &str| {
            self.dir
                .as_deref()
                .and_then(|d| fs::read_to_string(d.join(name)).ok())
                .unwrap_or_default()
        };
        let low = self.low_planted.unwrap_or_else(crate::sys::disk_is_low);
        // Another build may judge differently, so the program's own file is part of the context.
        let build = std::env::current_exe()
            .and_then(fs::metadata)
            .map(|m| {
                (
                    m.len(),
                    std::os::unix::fs::MetadataExt::mtime(&m),
                    std::os::unix::fs::MetadataExt::ino(&m),
                )
            })
            .unwrap_or_default();
        crate::owners::fnv1a(&format!(
            "{build:?}\0{}\0{}\0{}\0{low}\0{}",
            self.boot_ms / 600_000,
            file("rules.json"),
            file("settings.json"),
            self.with_extras,
        ))
    }

    fn owner_mark(&mut self, path: &str, rule: Option<&str>) -> u8 {
        let Some(owners) = self.taken.as_mut().and_then(|t| t.owners.as_mut()) else {
            return 0;
        };
        let answer = if rule == Some("session-scratch") {
            owners.ask_item(&scratch_item(path))
        } else {
            owners.ask(path)
        };
        match answer {
            OwnerAnswer::Unknown => 1,
            OwnerAnswer::Mine { .. } => 2,
            OwnerAnswer::Over { .. } => 3,
            OwnerAnswer::NotMine => 4,
        }
    }
}

impl crate::run::Judge for Judging {
    fn note_events(&mut self, dirty: &crate::events::Dirty) {
        if dirty.rescan || dirty.files_lost {
            self.kept.desktop.events_lost();
        } else {
            self.kept.desktop.note_dirty_files(&dirty.records);
        }
    }

    fn note_plain(&mut self, copies: Vec<(String, String)>) {
        self.plain_git.clear();
        self.plain = copies.into_iter().collect();
        self.plain_sorted = self.plain.keys().cloned().collect();
        self.plain_sorted.sort_unstable();
    }

    fn owner_of(&mut self, path: &str) -> Option<(String, String)> {
        self.taken.as_ref()?.owners.as_ref()?.named_for(path)
    }

    fn look_print(&mut self) -> Option<String> {
        // The print needs only whether the owners and the process list can be read: the processes themselves are read
        // when a folder is first asked, so a walk that asks none reads none.
        self.begin_with(take_owners_look);
        self.fresh = true;
        let taken = self.taken.as_ref()?;
        let look = &taken.look;
        // The rules print of Node: the folder rules with the user's `rules.json`, and the boot minute.
        let user = self.dir.as_deref().and_then(|d| {
            crate::lookconf::read_json(&d.join("rules.json"))
                .ok()
                .flatten()
        });
        let boot =
            crate::sys::boot_ms().map_or(0, |b| ((b as f64) / 600_000.0 + 0.5).floor() as i64);
        let (entries, _) = crate::rules::folder_entries(user.as_ref());
        Some(crate::lookprint::look_print_rules(
            look.owners_readable,
            taken.procs_readable(),
            &entries,
            boot,
            false,
        ))
    }

    fn low_space(&self) -> bool {
        self.taken.as_ref().is_some_and(|t| t.look.low_space)
    }

    fn end(&mut self) {
        self.fresh_at = None;
        self.taken = None;
        self.fresh = false;
        self.kept.procs = Default::default();
    }

    fn begin(&mut self) {
        self.begin_with(take_look_with);
    }

    fn ask(&mut self, path: &str) -> Verdict {
        self.ask_asked(path).0
    }

    fn find_extra(&mut self) -> Vec<(String, &'static str)> {
        if !self.with_extras {
            return Vec::new();
        }
        if self.taken.is_none() {
            self.begin_with(take_look_with);
        }
        self.read_procs();
        let user = self.dir.as_deref().and_then(|d| {
            crate::lookconf::read_json(&d.join("rules.json"))
                .ok()
                .flatten()
        });
        let (entries, _) = crate::rules::folder_entries(user.as_ref());
        let repo_roots = entries
            .iter()
            .find_map(|e| e.marks.as_ref()?.get("repoRoots")?.as_str())
            .unwrap_or("")
            .to_string();
        let mark = |rule: &str, name: &str| {
            entries
                .iter()
                .find(|e| e.name == rule)
                .and_then(|e| e.marks.as_ref()?.get(name))
        };
        let text = |rule: &str, name: &str| {
            mark(rule, name)
                .and_then(crate::json::Json::as_str)
                .unwrap_or("")
                .to_string()
        };
        let test_dirs = text("test-folders", "testDirs");
        let module_dirs = text("module-caches", "moduleCacheDirs");
        let boards = self
            .dir
            .as_deref()
            .map(|d| read_conf(d).boards)
            .unwrap_or_default();
        let low = self.low_planted.unwrap_or_else(crate::sys::disk_is_low);
        let Some(t) = self.taken.as_mut() else {
            return Vec::new();
        };
        // With the records unreadable no board folder is found, as in Node.
        let (mut works, mut worktrees) = (Vec::new(), Vec::new());
        if t.owners.is_some() {
            works = boards.iter().filter_map(|b| b.work.clone()).collect();
            worktrees = boards.iter().map(|b| b.worktrees.clone()).collect();
        }
        // A cache or a checkout is in use when a process names it, so every one of the user's command lines is read
        // whole; the loop's own reading holds only some of them.
        full_lines(t.look.procs.iter_mut().flatten(), self.uid);
        let owners = t.owners.as_ref();
        let names_run = |p: &str| owners.is_some_and(|o| o.board_names(p));
        let sources = crate::extrarules::Sources {
            test_dirs: &test_dirs,
            module_dirs: &module_dirs,
            playwright_root: Some(format!("{}/Library/Caches/ms-playwright", self.paths.home)),
            works,
            worktrees,
            names_run: &names_run,
            home: &self.paths.home,
            registry: &self.paths.registry,
            repo_roots: &repo_roots,
            uid: self.uid,
            on: entries
                .iter()
                .filter(|e| e.on)
                .map(|e| e.name.clone())
                .collect(),
        };
        // Only these rules read the low space mark here; the cached look of the other rules stays as it was.
        let found = self.extras.find(&sources, &t.look);
        self.low = low;
        found
    }

    fn recheck_rule(&mut self, path: &str, rule: Option<&str>) -> (Verdict, u8) {
        self.read_procs();
        let stale = self.fresh_at.is_none_or(|at| at.elapsed() >= FRESH_FOR);
        if stale && !self.no_processes {
            if let Some(t) = self.taken.as_mut() {
                // Dated from before the read, so a slow read is not counted as young.
                self.fresh_at = Some(std::time::Instant::now());
                t.read_again(self.uid);
            }
        }
        let (verdict, question) = self.ask_rule(path, rule);
        // A scratch numbers row kept from before the restart never lets a folder go alone.
        let numbered = rule == Some("session-scratch")
            && std::path::Path::new(path)
                .parent()
                .and_then(std::path::Path::file_name)
                .is_some_and(|g| g == "s");
        if matches!(verdict, Verdict::Remove(_))
            && numbered
            && self
                .kept
                .transcripts
                .as_ref()
                .is_some_and(|t| t.borrow_mut().drop_saved())
        {
            return (Verdict::keep("its session records are being read again"), 1);
        }
        // The gate every rule passes on its way to a removal, whatever its own checks read.
        if let (Verdict::Remove(_), Some(t)) = (&verdict, self.taken.as_ref()) {
            let held = match (t.look.cwds.as_ref(), t.look.procs.as_ref()) {
                (Some(cwds), Some(procs)) => {
                    crate::ownnow::in_use(path, cwds, procs.iter().map(|p| p.command.as_str()))
                }
                _ => (!self.no_processes).then_some("processes could not be checked"),
            };
            if let Some(why) = held {
                return (Verdict::keep(why), 1);
            }
        }
        (verdict, question)
    }

    fn ask_rule(&mut self, path: &str, rule: Option<&str>) -> (Verdict, u8) {
        self.read_procs();
        let real = std::fs::canonicalize(path)
            .map_or_else(|_| path.to_string(), |p| p.to_string_lossy().into_owned());
        let place = self.place_of(&real);
        // A folder no rule matches in a temp place waits as that place's own entries do.
        let marks_of = match rule {
            None | Some("no-rule-folder") => place.or(rule),
            _ => rule,
        };
        let days = marks_of.and_then(|r| self.idle_marks.get(r).copied());
        // Idle days the user set, on the rule or on the temp place, are never shortened by low space.
        let set = [rule, place]
            .into_iter()
            .flatten()
            .any(|r| self.idle_set.contains(r));
        if let Some(t) = self.taken.as_mut() {
            t.look.idle_days = days.unwrap_or(crate::judge::DEFAULT_IDLE_DAYS);
            t.look.idle_set = set;
        }
        // The gates every rule passes, whatever judges it: the protected list, the folders no rule reaches, and a folder
        // that holds items with rules of their own.
        let out = self
            .protected_gate(path)
            .or_else(|| self.never_gate(path))
            .or_else(|| self.holds_gate(&real, rule))
            .unwrap_or_else(|| self.ask_ruled(path, rule));
        if let Some(t) = self.taken.as_mut() {
            t.look.idle_days = crate::judge::DEFAULT_IDLE_DAYS;
            t.look.idle_set = false;
        }
        out
    }

    fn ask_asked(&mut self, path: &str) -> (Verdict, u8) {
        self.read_procs();
        match self.taken.as_mut() {
            Some(t) => judge_folder_asked(t, path),
            None => crate::judge::judge_asked(
                &Item::Folder(
                    Folder {
                        path: path.to_string(),
                        ..Folder::default()
                    },
                    OwnerAnswer::Unknown,
                    GitAnswer::Unknown,
                ),
                &crate::judge::Look::default(),
            ),
        }
    }
}

/// Whether a path of the sorted list is `dir` or sits inside it. The paths inside `dir` follow `dir/` in the order,
/// so one search finds them.
fn holds_in_sorted(sorted: &[String], dir: &str) -> bool {
    let dir = dir.trim_end_matches('/');
    if dir.is_empty() {
        return !sorted.is_empty();
    }
    if sorted.binary_search_by(|h| h.as_str().cmp(dir)).is_ok() {
        return true;
    }
    let inside = format!("{dir}/");
    let at = sorted.partition_point(|h| h.as_str() < inside.as_str());
    sorted.get(at).is_some_and(|h| h.starts_with(&inside))
}

/// How long one fresh read of the processes serves the removals of a batch.
const FRESH_FOR: std::time::Duration = std::time::Duration::from_secs(3);

impl Judging {
    /// A keep when the protected list names the folder, what holds it or what is inside it, links followed; also when
    /// that list cannot be read.
    fn protected_gate(&self, path: &str) -> Option<(Verdict, u8)> {
        let look = &self.taken.as_ref()?.look;
        let real = std::fs::canonicalize(path).ok();
        let real = real.as_deref().and_then(std::path::Path::to_str);
        for p in [Some(path), real].into_iter().flatten() {
            match crate::judge::protected_hit(look, Some(p), "") {
                Err(()) => return Some((Verdict::keep("the protected list cannot be read"), 5)),
                Ok(Some(hit)) => {
                    return Some((Verdict::keep(&format!("it is protected ({hit})")), 5))
                }
                Ok(None) => {}
            }
        }
        None
    }

    /// A keep when the folder is in, is or holds a folder no rule reaches.
    fn never_gate(&self, path: &str) -> Option<(Verdict, u8)> {
        let look = &self.taken.as_ref()?.look;
        crate::judge::never_reached(path, &look.never_reached)
            .map(|name| (Verdict::Keep(format!("no rule reaches {name}")), 0))
    }

    /// The temp rule of the temp place `real` is inside.
    fn place_of(&self, real: &str) -> Option<&'static str> {
        let p = std::path::Path::new(real);
        self.places
            .iter()
            .find(|(root, _)| p != std::path::Path::new(root) && p.starts_with(root))
            .map(|(_, rule)| *rule)
    }

    /// A keep, under the rules that take a folder whole for its age alone, when it holds a temp place, a board's folder
    /// or a plain copy, or is a group folder of the scratch root: what is inside has rules of its own.
    fn holds_gate(&self, real: &str, rule: Option<&str>) -> Option<(Verdict, u8)> {
        if !matches!(
            rule,
            None | Some("no-rule-folder" | "temp-entries" | "private-tmp-folders")
        ) {
            return None;
        }
        let p = std::path::Path::new(real);
        let group = self
            .scratch_root
            .as_deref()
            .is_some_and(|s| p.parent() == Some(std::path::Path::new(s)));
        let holds = self
            .held
            .iter()
            .chain(self.scratch_root.iter())
            .any(|h| std::path::Path::new(h).starts_with(p))
            || holds_in_sorted(&self.plain_sorted, real);
        (group || holds).then(|| {
            (
                Verdict::keep("it holds folders that have their own rules"),
                0,
            )
        })
    }

    /// The verdict of the rule that found the folder.
    fn ask_ruled(&mut self, path: &str, rule: Option<&str>) -> (Verdict, u8) {
        use crate::run::Judge as _;
        if let Some(t) = self.taken.as_mut() {
            let was = std::mem::replace(&mut t.look.low_space, self.low);
            let extra = self.extras.judge_as(path, rule.unwrap_or(""), &t.look);
            t.look.low_space = was;
            if let Some(v) = extra {
                return (crate::rulejudge::gate_folder(rule.unwrap_or(""), v), 0);
            }
        }
        if rule == Some("session-scratch") {
            if let Some(t) = self.taken.as_mut() {
                return judge_scratch_asked(t, path);
            }
        }
        if let Some(r @ ("temp-entries" | "private-tmp-folders")) = rule {
            if let Some(t) = self.taken.as_mut() {
                return judge_temp_asked(t, path, r);
            }
        }
        if rule == Some("plain-copies") {
            if let (Some(t), Some(repo)) = (self.taken.as_mut(), self.plain.get(path)) {
                let git = self.plain_git.source(repo);
                // The plain-copy judge is the whole rule: no other folder judge speaks for a copy.
                return judge_plain_asked(t, path, &git);
            }
        }
        // A board's folder is asked the owner questions, as in Node: under the low mark its idle days are shorter, and
        // its reason names the rule.
        let board = rule.filter(|r| crate::extrarules::BOARD_RULES.contains(r));
        let low = self.low;
        let was = self
            .taken
            .as_mut()
            .filter(|_| board.is_some())
            .map(|t| std::mem::replace(&mut t.look.low_space, low));
        let (mut verdict, question) = self.ask_asked(path);
        if let (Some(was), Some(t)) = (was, self.taken.as_mut()) {
            t.look.low_space = was;
        }
        if let Some(r) = board {
            if let Verdict::Remove(why) = &verdict {
                let about = crate::rulejudge::rule(r).map_or("", |x| x.about.as_str());
                let tail = why.split_once("; ").map_or("", |(_, t)| t);
                verdict = Verdict::Remove(format!("rule {r}: {about}; {tail}"));
            }
        }
        match rule {
            Some(r) => (crate::rulejudge::gate_folder(r, verdict), question),
            None => (verdict, question),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_process_that_ended_before_the_read_does_not_count_as_unreadable() {
        let ended = |_: i32| true;
        let alive = |_: i32| false;
        assert_eq!(
            super::ended_is_empty::<String>(None, 7, &ended),
            Some(String::new())
        );
        assert_eq!(
            super::ended_is_empty::<Vec<String>>(None, 7, &ended),
            Some(vec![])
        );
        assert_eq!(super::ended_is_empty::<String>(None, 7, &alive), None);
        assert_eq!(
            super::ended_is_empty(Some("/a".to_string()), 7, &ended),
            Some("/a".to_string())
        );
    }

    use super::*;

    #[test]
    fn a_sorted_list_tells_whether_a_path_is_or_sits_inside_a_folder() {
        let mut l: Vec<String> = ["/a/b-x", "/a/b/c/d", "/a/e", "/z"]
            .map(String::from)
            .into();
        l.sort_unstable();
        assert!(holds_in_sorted(&l, "/a/b"));
        assert!(holds_in_sorted(&l, "/a/b/c"));
        assert!(holds_in_sorted(&l, "/a/b/c/d"));
        assert!(holds_in_sorted(&l, "/a/e"));
        assert!(holds_in_sorted(&l, "/"));
        assert!(!holds_in_sorted(&l, "/a/b/c/d/e"));
        assert!(!holds_in_sorted(&l, "/a/b-"));
        assert!(!holds_in_sorted(&l, "/a/ee"));
        assert!(!holds_in_sorted(&[], "/"));
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("sj-look-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn a_working_folder_is_read_after_the_vnode_info_and_stops_at_the_nul() {
        let mut b = vec![0u8; VNODEPATHINFO_SIZE];
        b[CWD_AT..CWD_AT + 6].copy_from_slice(b"/a/b/c");
        assert_eq!(parse_cwd(&b).as_deref(), Some("/a/b/c"));
        assert_eq!(parse_cwd(&[0u8; 10]), None);
        assert_eq!(parse_cwd(&vec![0u8; VNODEPATHINFO_SIZE]), None);
    }

    #[test]
    fn only_the_vnode_descriptors_are_listed_and_a_path_is_read_after_its_header() {
        let mut b = Vec::new();
        for (fd, kind) in [(0i32, 1u32), (3, 2), (4, 1)] {
            b.extend(fd.to_le_bytes());
            b.extend(kind.to_le_bytes());
        }
        assert_eq!(parse_vnode_fds(&b), vec![0, 4]);
        let mut p = vec![0u8; FD_PATH_SIZE];
        p[FD_PATH_AT..FD_PATH_AT + 4].copy_from_slice(b"/x/y");
        assert_eq!(parse_fd_path(&p).as_deref(), Some("/x/y"));
    }

    #[test]
    fn git_is_unknown_with_a_git_entry_inside_and_not_a_repo_without() {
        let plain = scratch("plain");
        fs::create_dir_all(plain.join("a/b")).unwrap();
        let with = scratch("with");
        fs::create_dir_all(with.join("a/.git")).unwrap();
        // The temp folder itself sits in no repository on a build machine.
        let above = std::env::temp_dir().join(".git").exists();
        if !above {
            assert_eq!(git_of_folder(plain.to_str().unwrap()), GitAnswer::NotARepo);
        }
        assert_eq!(git_of_folder(with.to_str().unwrap()), GitAnswer::Unknown);
        assert_eq!(git_of_folder("/no/such/folder"), GitAnswer::Unknown);
    }

    #[test]
    fn the_flags_that_forbid_removal_are_named_and_a_plain_folder_has_none() {
        assert!(forbids_removal(0x2) && forbids_removal(0x2_0000) && forbids_removal(0x4));
        assert!(!forbids_removal(0) && !forbids_removal(0x1));
        let d = scratch("flags");
        assert!(flagged_in(d.to_str().unwrap()).is_empty());
        assert_eq!(flagged_in("/no/such/folder"), vec!["/no/such/folder"]);
    }

    #[test]
    fn the_roots_no_rule_reaches_name_the_downloads_and_the_session_history() {
        let roots = never_reached_roots("/h", Some("/c"));
        assert!(roots.contains(&("Downloads".to_string(), "/h/Downloads".to_string())));
        assert!(roots.contains(&(
            "Claude session history".to_string(),
            "/c/projects".to_string()
        )));
        assert!(roots.contains(&("app data".to_string(), "/h/Library/Containers".to_string())));
    }

    #[test]
    fn session_places_sit_under_the_home() {
        let p = SessionPaths::under("/h");
        assert_eq!(p.history_dir, "/h/.claude/projects");
        assert!(p.sessions_dir.ends_with("Claude/claude-code-sessions"));
    }

    #[test]
    fn the_look_holds_the_home_and_a_protected_list_read_from_the_process_list() {
        let paths = SessionPaths::under("/nonexistent-home");
        let l = take_look(&paths, &mut Kept::default(), 0, 0, 0, None).look;
        assert_eq!(l.home.as_deref(), Some("/nonexistent-home"));
        // Both a read list and an unreadable one leave a protected list: the user's own alone when no process list.
        assert!(l.protected.is_some());
    }

    #[test]
    fn a_judge_lets_go_of_its_look_and_its_process_cache_when_a_walk_ends() {
        use crate::run::Judge;
        let mut j = Judging::new(SessionPaths::under("/nonexistent-home"), None, 0, None);
        j.begin();
        assert!(j.taken.is_some());
        j.end();
        assert!(j.taken.is_none() && !j.fresh);
        // The next walk takes a new look.
        j.begin();
        assert!(j.taken.is_some());
    }
}

#[cfg(test)]
mod print_tests {
    use super::{folder_print, print_text};

    #[test]
    fn an_inode_above_two_to_the_53_is_written_as_javascript_writes_it() {
        // Node: `${st.ino}` of an inode 1152921500312570904 is 1152921500312570900.
        let p = print_text(
            (1798279367, 116930511),
            (1798279367, 0),
            1152921500312570904,
        );
        assert_eq!(p, "1798279367116.9304:1798279367000:1152921500312570900");
        assert_eq!(print_text((1, 0), (2, 500000), 18326), "1000:2000.5:18326");
    }

    #[test]
    fn a_folder_has_a_print_and_a_file_or_a_missing_path_has_none() {
        let dir = std::env::temp_dir().join(format!("sj-print-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = folder_print(dir.to_str().unwrap()).unwrap();
        assert_eq!(p.split(':').count(), 3);
        // Node's rules print is `mtimeMs:ctimeMs:ino`, so the cache's own keeps are read back only in this order.
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::symlink_metadata(&dir).unwrap();
        let parts: Vec<&str> = p.split(':').collect();
        assert_eq!(parts[2], m.ino().to_string());
        assert_eq!(
            parts[0].split('.').next().unwrap(),
            (m.mtime() * 1000 + m.mtime_nsec() / 1_000_000).to_string()
        );
        let f = dir.join("f");
        std::fs::write(&f, "x").unwrap();
        assert!(folder_print(f.to_str().unwrap()).is_none());
        assert!(folder_print("/no/such/path").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
