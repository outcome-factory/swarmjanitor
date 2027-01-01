//! The git of the plain-copy judge: the three answers `plaincopy::GitSource` asks, read by starting `git` in a known
//! repository. It is the second place the crate starts a program (`tests/no_harm.rs` allows `command.rs` and this file
//! only). Every call is a read: `rev-parse`, `log`, `remote`, `for-each-ref` and `rev-list`, in a folder anyone may
//! have written (`GIT_SAFE`, no pointer variable, no prompt). The judge asks git only when every cheaper question of a
//! copy has passed, so a turn that finds no copy starts none.

use crate::consts::{GIT_POINTERS, GIT_SAFE};
use crate::plaincopy::{commit_of_tree_line, Algo, GitSource};
use std::cell::Cell;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

/// Git in one known repository; `starts` counts the programs started.
pub struct GitCli {
    repo: String,
    pub starts: Cell<u32>,
}

impl GitCli {
    pub fn new(repo: &str) -> GitCli {
        GitCli {
            repo: repo.to_string(),
            starts: Cell::new(0),
        }
    }

    fn cmd(&self, args: &[&str]) -> Command {
        self.starts.set(self.starts.get() + 1);
        crate::report::count_program();
        let mut c = Command::new("git");
        c.args(GIT_SAFE).arg("-C").arg(&self.repo).args(args);
        for n in GIT_POINTERS {
            c.env_remove(n);
        }
        c.env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        c
    }

    /// Nothing changed or untracked; `None` when git could not say.
    pub fn clean(&self) -> Option<bool> {
        self.text(&[
            "--no-optional-locks",
            "status",
            "--porcelain",
            "--untracked-files=all",
        ])
        .map(|t| t.is_empty())
    }

    /// `check-ignore` accepts `rel`.
    pub fn ignored(&self, rel: &str) -> bool {
        self.text(&["check-ignore", "-q", "--", rel]).is_some()
    }

    /// Git tracks a file at or under `rel`; `None` when git could not say.
    pub fn tracked(&self, rel: &str) -> Option<bool> {
        self.text(&["ls-files", "--", rel]).map(|t| !t.is_empty())
    }

    /// Every one of `files` is committed and unchanged.
    pub fn committed(&self, files: &[&str]) -> bool {
        files.iter().all(|f| {
            self.text(&["ls-files", "--error-unmatch", "--", f])
                .is_some()
                && self
                    .text(&["--no-optional-locks", "status", "--porcelain", "--", f])
                    .is_some_and(|t| t.is_empty())
        })
    }

    fn text(&self, args: &[&str]) -> Option<String> {
        let o = self.cmd(args).output().ok()?;
        o.status
            .success()
            .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    }
}

/// A repository's own setting that runs a command or points git elsewhere (`UNSAFE_KEY` of the Node judge).
fn unsafe_key(key: &str) -> bool {
    key.starts_with("filter.")
        || key.starts_with("include")
        || key.starts_with("url.")
        || key.starts_with("credential.")
        || key.starts_with("protocol.")
        || [
            "core.sshcommand",
            "core.gitproxy",
            "core.alternaterefscommand",
            "core.worktree",
        ]
        .contains(&key)
        || (key.starts_with("remote.")
            && [".uploadpack", ".receivepack", ".vcs", ".proxy"]
                .iter()
                .any(|e| key.ends_with(e)))
}

/// True when a remote's address names a host (`scheme://` or `host:path`), not a folder on this disk.
fn is_host_remote(url: &str) -> bool {
    !url.starts_with("file://")
        && url
            .find(['/', ':'])
            .is_some_and(|i| i > 0 && url.as_bytes()[i] == b':')
}

const HALF_DONE: [&str; 6] = [
    "rebase-merge",
    "rebase-apply",
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "BISECT_LOG",
];
const COULD_NOT_SAY: &str = "a git checkout that could not be checked";

impl GitCli {
    /// Why the clone this reads is not saved on a host, or `None` when it is (`cloneSaved` of the Node judge): no
    /// changed, untracked or stashed file, no ignored file that is not a known cache, a remote on a host, every commit
    /// of every branch, tag and the detached HEAD on a branch of such a remote, no linked worktree, no borrowed or lent
    /// objects, no half-done operation and no lock. A remote that is a folder on this disk is asked live, see `source_holds`. Every
    /// question that git cannot answer keeps the clone. `lent`: another clone borrows its objects.
    pub fn clone_keep(&self, lent: bool, roots: &[String]) -> Option<String> {
        use std::path::Path;
        let some = |s: &str| Some(s.to_string());
        let path = Path::new(&self.repo);
        let git_dir = path.join(".git");
        if std::fs::symlink_metadata(git_dir.join("HEAD")).is_err() {
            return some("a git checkout whose git folder has no HEAD");
        }
        if let Ok(cfg) = std::fs::read_to_string(git_dir.join("config")) {
            let names = |l: &str| {
                let l = l.trim_start().to_lowercase();
                l.starts_with("[remote") || l.starts_with("[include")
            };
            if !cfg.lines().any(names) {
                return some("it has no remote on a host");
            }
        }
        let Some(keys) = self.text(&["config", "--list", "--show-scope", "--name-only"]) else {
            return some(COULD_NOT_SAY);
        };
        for line in keys.lines() {
            let (scope, key) = line.split_once('\t').unwrap_or((line, ""));
            if (scope == "local" || scope == "worktree") && unsafe_key(key) {
                return some("git settings that run a command or point elsewhere");
            }
        }
        let Some(ids) = self.text(&[
            "rev-parse",
            "--show-toplevel",
            "--absolute-git-dir",
            "--git-common-dir",
        ]) else {
            return some(COULD_NOT_SAY);
        };
        let ids: Vec<&str> = ids.lines().collect();
        let real = |p: &Path| std::fs::canonicalize(p).ok();
        if ids.len() != 3
            || real(Path::new(ids[0])) != real(path)
            || real(Path::new(ids[1])) != real(&path.join(ids[2]))
        {
            return some(COULD_NOT_SAY);
        }
        if HALF_DONE.iter().any(|n| git_dir.join(n).exists()) {
            return some("a git operation is half done");
        }
        let Ok(rd) = std::fs::read_dir(&git_dir) else {
            return some(COULD_NOT_SAY);
        };
        if rd
            .flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".lock"))
        {
            return some("a git lock is there");
        }
        if git_dir
            .join("objects")
            .join("info")
            .join("alternates")
            .exists()
        {
            return some("it borrows git objects from another clone");
        }
        if lent {
            return some("another clone borrows its git objects");
        }
        let Some(trees) = self.text(&["worktree", "list", "--porcelain"]) else {
            return some(COULD_NOT_SAY);
        };
        if crate::gitq::parse_worktree_porcelain(&trees)
            .iter()
            .skip(1)
            .any(|t| !t.prunable)
        {
            return some("a linked worktree belongs to it");
        }
        let Some(status) = self.text(&[
            "status",
            "--porcelain",
            "-z",
            "--ignored=matching",
            "--untracked-files=all",
        ]) else {
            return some("a changed or untracked file");
        };
        let lines: Vec<&str> = status.split('\0').filter(|l| !l.is_empty()).collect();
        if lines.iter().any(|l| !l.starts_with("!! ")) {
            return some("a changed or untracked file");
        }
        if lines.iter().any(|l| {
            let name = l[3..]
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("");
            !crate::plaincopy::CACHE_SEGMENTS.contains(&name)
        }) {
            return some("an ignored file that is not a known cache");
        }
        match self.text(&["for-each-ref", "--count=1", "refs/stash"]) {
            Some(s) if s.is_empty() => {}
            Some(_) => return some("a stashed file"),
            None => return some(COULD_NOT_SAY),
        }
        let urls = self
            .text(&["config", "--local", "--get-regexp", "^remote\\..*\\.url$"])
            .unwrap_or_default();
        let urls: Vec<&str> = urls
            .lines()
            .filter_map(|l| l.split_once(' ').map(|(_, u)| u.trim()))
            .filter(|u| !u.is_empty())
            .collect();
        let hosted = urls.iter().any(|u| is_host_remote(u));
        let sources: Vec<String> = urls
            .iter()
            .filter(|u| !is_host_remote(u))
            .map(|u| local_remote(path, u))
            .collect();
        if !hosted && sources.is_empty() {
            return some("it has no remote on a host");
        }
        let missing = "a commit on a branch, tag or detached HEAD is on no branch of a host remote, or git could not say";
        let Some(remotes) = self.text(&["remote"]) else {
            return some(missing);
        };
        let mut shas: Vec<String> = Vec::new();
        for r in remotes.lines().filter(|r| !r.is_empty()) {
            let Some(url) = self.text(&["remote", "get-url", r]) else {
                return some(missing);
            };
            if !is_host_remote(&url) {
                continue;
            }
            let Some(refs) = self.text(&[
                "for-each-ref",
                "--format=%(objectname)",
                &format!("refs/remotes/{r}/"),
            ]) else {
                return some(missing);
            };
            shas.extend(refs.lines().filter(|s| is_sha(s)).map(String::from));
        }
        if hosted {
            let mut args = vec![
                "rev-list",
                "--count",
                "--max-count=1",
                "--all",
                "HEAD",
                "--not",
            ];
            args.extend(shas.iter().map(String::as_str));
            if let Some(0) = self.text(&args).and_then(|n| n.parse::<u32>().ok()) {
                return None;
            }
        }
        if sources.is_empty() {
            return some(missing);
        }
        self.source_holds(&shas, &sources, roots)
    }

    /// Why the source folders of this clone do not hold its commits, asked of each source itself now (`sourceHolds` of
    /// the Node judge): every tip of the clone that no host remote branch names must be on a branch or tag of one
    /// lasting source. A source that is gone, no repository, set to run a command, temporary or a clone this pass may
    /// remove does not count; a source that borrows objects from this clone keeps it whichever holds the commits.
    fn source_holds(
        &self,
        host: &[String],
        sources: &[String],
        roots: &[String],
    ) -> Option<String> {
        use std::path::Path;
        let some = |s: &str| Some(s.to_string());
        let tips = (|| {
            let refs = self.text(&["for-each-ref", "--format=%(objectname)"])?;
            let head = self.text(&["rev-parse", "HEAD"])?;
            let mut tips: Vec<String> = Vec::new();
            for sha in refs.lines().chain(std::iter::once(head.as_str())) {
                if is_sha(sha) && !host.iter().any(|h| h == sha) && !tips.iter().any(|t| t == sha) {
                    tips.push(sha.to_string());
                }
            }
            Some(tips)
        })();
        let Some(tips) = tips.filter(|t| !t.is_empty() && t.len() <= SOURCE_TIPS) else {
            return some(SOURCE_MISSING);
        };
        let reals: Vec<Option<String>> = sources
            .iter()
            .map(|d| {
                std::fs::canonicalize(d)
                    .ok()
                    .map(|p| p.to_string_lossy().to_string())
            })
            .collect();
        let Ok(clone) = std::fs::canonicalize(&self.repo) else {
            return some(SOURCE_MISSING);
        };
        let clone = clone.to_string_lossy().to_string();
        if reals.iter().flatten().any(|r| {
            [format!("{r}/.git"), r.clone()]
                .iter()
                .any(|g| borrows_from(Path::new(g), &clone))
        }) {
            return some(SOURCE_BORROW);
        }
        let mut why: Option<String> = None;
        for real in &reals {
            let r = match real {
                None => Some(SOURCE_UNREADABLE.to_string()),
                Some(real) => ask_source(real, &clone, &tips, roots),
            };
            let w = r?;
            why.get_or_insert(w);
        }
        why.or_else(|| some(SOURCE_MISSING))
    }
}

const SOURCE_TIPS: usize = 500;
const SOURCE_MISSING: &str =
    "a commit of it is on no branch or tag of its source folder now, or git could not say";
const SOURCE_UNREADABLE: &str =
    "its source folder is gone, cannot be read, or is no git repository";
const SOURCE_TEMPORARY: &str =
    "its source folder is itself temporary or a clone this pass may remove";
const SOURCE_BORROW: &str = "its source folder borrows git objects from it";

fn is_sha(s: &str) -> bool {
    (40..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The folder a remote's address names: `file://` stripped, else the address taken from the clone's folder.
fn local_remote(clone: &std::path::Path, url: &str) -> String {
    match url.strip_prefix("file://") {
        Some(p) => p.to_string(),
        None if url.starts_with('/') => url.to_string(),
        None => clone.join(url).to_string_lossy().to_string(),
    }
}

/// True when the git folder `git_dir` lists objects of `clone` among its alternates.
fn borrows_from(git_dir: &std::path::Path, clone: &str) -> bool {
    let objects = git_dir.join("objects");
    let Ok(text) = std::fs::read_to_string(objects.join("info").join("alternates")) else {
        return false;
    };
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .any(|l| crate::liveness::within(&objects.join(l).to_string_lossy(), clone))
}

/// Why the source folder `real` does not hold every tip now, asked of the source itself; `None` when it does.
fn ask_source(real: &str, clone: &str, tips: &[String], roots: &[String]) -> Option<String> {
    let some = |s: &str| Some(s.to_string());
    if real == clone
        || clone.starts_with(&format!("{real}/"))
        || real.split('/').any(|n| n == ".outcome-factory")
        || roots.iter().any(|r| crate::liveness::within(real, r))
    {
        return some(SOURCE_TEMPORARY);
    }
    let src = GitCli::new(real);
    let Some(ids) = src.text(&["rev-parse", "--absolute-git-dir", "--is-bare-repository"]) else {
        return some(SOURCE_UNREADABLE);
    };
    let mut lines = ids.lines();
    let (git_dir, bare) = (lines.next().unwrap_or(""), lines.next().unwrap_or(""));
    let canon = |p: &std::path::Path| std::fs::canonicalize(p).ok();
    let top = if bare == "true" {
        canon(std::path::Path::new(git_dir))
    } else {
        canon(&std::path::Path::new(git_dir).join(".."))
    };
    if top != canon(std::path::Path::new(real)) {
        return some(SOURCE_UNREADABLE);
    }
    let Some(keys) = src.text(&["config", "--list", "--show-scope", "--name-only"]) else {
        return some(SOURCE_UNREADABLE);
    };
    if keys.lines().any(|line| {
        let (scope, key) = line.split_once('\t').unwrap_or((line, ""));
        (scope == "local" || scope == "worktree") && unsafe_key(key)
    }) {
        return some(SOURCE_UNREADABLE);
    }
    let mut args = vec!["rev-list", "--count", "--max-count=1"];
    args.extend(tips.iter().map(String::as_str));
    args.extend(["--not", "--branches", "--tags"]);
    match src.text(&args).as_deref() {
        Some("0") => None,
        _ => some(SOURCE_MISSING),
    }
}

impl GitSource for GitCli {
    fn algo(&self) -> Algo {
        match self.text(&["rev-parse", "--show-object-format"]).as_deref() {
            Some("sha256") => Algo::Sha256,
            _ => Algo::Sha1,
        }
    }

    fn commit_of_tree(&self, tree: &str) -> Result<Option<String>, String> {
        let mut child = self
            .cmd(&["log", "--remotes", "--format=%T %H"])
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let out = child.stdout.take().ok_or("no output")?;
        let mut found = None;
        for line in BufReader::new(out).lines() {
            let Ok(line) = line else { break };
            if let Some(c) = commit_of_tree_line(&line, tree) {
                found = Some(c);
                break;
            }
        }
        let read_all = found.is_none();
        // Dropping the pipe ends git with a broken pipe once the match is found.
        let status = child.wait().map_err(|e| e.to_string())?;
        if found.is_some() || (read_all && status.success()) {
            Ok(found)
        } else {
            Err("git log failed".into())
        }
    }

    fn remote_holds(&self, commit: &str) -> Option<bool> {
        let remotes = self.text(&["remote"])?;
        let mut shas = Vec::new();
        for r in remotes.lines().filter(|r| !r.is_empty()) {
            let url = self.text(&["remote", "get-url", r])?;
            let local = url.starts_with("file://") || !url.contains(':');
            if local && !std::path::Path::new(url.trim_start_matches("file://")).exists() {
                continue;
            }
            let refs = self.text(&[
                "for-each-ref",
                "--format=%(objectname)",
                &format!("refs/remotes/{r}/"),
            ])?;
            shas.extend(refs.lines().map(String::from));
        }
        let mut args = vec!["rev-list", "--count", "--max-count=1", commit, "--not"];
        args.extend(shas.iter().map(String::as_str));
        Some(self.text(&args)?.parse::<u32>().ok()? == 0)
    }
}

/// The most trees one repository's map holds, and all maps together. Past the first the repository is asked copy by
/// copy (`GitCli`); past the second every map is dropped and built again when next asked.
const TREES_PER_REPO: usize = 60_000;
const TREES_TOTAL: usize = 120_000;

/// The commits of one repository that an existing remote holds, as (first 16 hex of the tree, first 16 hex of the
/// commit) sorted by tree; the newest commit of a tree comes first, as `git log --remotes` prints it.
struct RepoTrees {
    algo: Algo,
    rows: Vec<(u64, u64)>,
}

fn head16(hex: &str) -> Option<u64> {
    u64::from_str_radix(hex.get(..16)?, 16).ok()
}

/// The repository's object format and the remotes that still exist, read from its own config file; `None` when the
/// file is not a plain one (a linked worktree, an include) so git itself must be asked.
fn read_config(repo: &str) -> Option<(Algo, Vec<String>)> {
    let text = std::fs::read_to_string(format!("{repo}/.git/config")).ok()?;
    let mut section = String::new();
    let mut algo = Algo::Sha1;
    let mut remotes: Vec<(String, String)> = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(head) = line.strip_prefix('[').and_then(|l| l.split(']').next()) {
            let (s, n) = head.split_once(' ').unwrap_or((head, ""));
            section = s.to_ascii_lowercase();
            let name = n.trim().trim_matches('"').to_string();
            if section.starts_with("include") {
                return None;
            }
            if section == "remote" {
                remotes.push((name.clone(), String::new()));
            }
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().trim_matches('"'));
        if section == "extensions" && k == "objectformat" && v.eq_ignore_ascii_case("sha256") {
            algo = Algo::Sha256;
        }
        if section == "remote" && k == "url" {
            remotes.last_mut()?.1 = v.to_string();
        }
    }
    let mut live = Vec::new();
    for (n, url) in remotes {
        if n.is_empty() || n.contains(['*', '?', '[', '\\']) {
            return None;
        }
        let local = url.starts_with("file://") || !url.contains(':');
        let dir = url.trim_start_matches("file://");
        let at = if dir.starts_with('/') {
            std::path::PathBuf::from(dir)
        } else {
            std::path::Path::new(repo).join(dir)
        };
        if !(local && !at.exists()) {
            live.push(n);
        }
    }
    Some((algo, live))
}

impl RepoTrees {
    /// One git start reads every commit an existing remote holds; `None` when that cannot be held or read.
    fn build(repo: &str) -> Option<RepoTrees> {
        let (algo, remotes) = read_config(repo)?;
        if remotes.is_empty() {
            return Some(RepoTrees {
                algo,
                rows: Vec::new(),
            });
        }
        let want = if algo == Algo::Sha256 { 64 } else { 40 };
        let mut args = vec!["log".to_string(), "--format=%T %H".to_string()];
        args.extend(remotes.iter().map(|r| format!("--remotes={r}")));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut child = GitCli::new(repo)
            .cmd(&args)
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        let out = child.stdout.take()?;
        let mut rows = Vec::new();
        let mut whole = true;
        for line in BufReader::new(out).lines() {
            let Ok(line) = line else {
                whole = false;
                break;
            };
            let parsed = line
                .split_once(' ')
                .filter(|(t, c)| t.len() == want && c.len() == want);
            let Some((t, c)) = parsed else {
                whole = false;
                break;
            };
            let (Some(t), Some(c)) = (head16(t), head16(c)) else {
                whole = false;
                break;
            };
            rows.push((t, c));
            if rows.len() > TREES_PER_REPO {
                whole = false;
                break;
            }
        }
        let status = child.wait().ok();
        if !whole || !status.is_some_and(|s| s.success()) {
            return None;
        }
        // Stable, so the newest commit of a tree stays first among equals.
        rows.sort_by_key(|r| r.0);
        rows.dedup_by_key(|r| r.0);
        rows.shrink_to_fit();
        Some(RepoTrees { algo, rows })
    }

    fn commit_of(&self, tree: &str) -> Option<String> {
        let key = head16(tree)
            .filter(|_| tree.len() == if self.algo == Algo::Sha256 { 64 } else { 40 })?;
        let at = self.rows.binary_search_by_key(&key, |r| r.0).ok()?;
        Some(format!("{:016x}", self.rows[at].1))
    }
}

/// What a walk knows of the plain copies' repositories: one map for each, built by one git start when its first copy is
/// asked, so a copy costs no start. A repository that cannot be mapped is asked copy by copy. The walk drops it all.
#[derive(Default)]
pub struct PlainGit {
    repos: std::cell::RefCell<std::collections::HashMap<String, Option<std::rc::Rc<RepoTrees>>>>,
    held: Cell<usize>,
}

impl PlainGit {
    pub fn clear(&self) {
        self.repos.borrow_mut().clear();
        self.held.set(0);
    }

    /// The git source of the copies of `repo`.
    pub fn source<'a>(&'a self, repo: &str) -> CopyGit<'a> {
        CopyGit {
            plain: self,
            repo: repo.to_string(),
            cli: GitCli::new(repo),
        }
    }

    fn trees(&self, repo: &str) -> Option<std::rc::Rc<RepoTrees>> {
        if let Some(t) = self.repos.borrow().get(repo) {
            return t.clone();
        }
        let built = RepoTrees::build(repo).map(std::rc::Rc::new);
        if let Some(t) = &built {
            if self.held.get() + t.rows.len() > TREES_TOTAL {
                self.clear();
            }
            self.held.set(self.held.get() + t.rows.len());
        }
        self.repos
            .borrow_mut()
            .insert(repo.to_string(), built.clone());
        built
    }
}

/// `GitSource` of one plain copy: the repository's map when it has one, else git copy by copy. A commit the map gives is
/// held by an existing remote by how the map was read, so `remote_holds` starts nothing; its text is 16 hex characters.
pub struct CopyGit<'a> {
    plain: &'a PlainGit,
    repo: String,
    cli: GitCli,
}

impl GitSource for CopyGit<'_> {
    fn algo(&self) -> Algo {
        match self.plain.trees(&self.repo) {
            Some(t) => t.algo,
            None => self.cli.algo(),
        }
    }

    fn commit_of_tree(&self, tree: &str) -> Result<Option<String>, String> {
        match self.plain.trees(&self.repo) {
            Some(t) => Ok(t.commit_of(tree)),
            None => self.cli.commit_of_tree(tree),
        }
    }

    fn remote_holds(&self, commit: &str) -> Option<bool> {
        match self.plain.trees(&self.repo) {
            Some(_) => Some(true),
            None => self.cli.remote_holds(commit),
        }
    }
}

impl GitCli {
    /// What git says of the checkout this holds, for the check of unsaved work before a process is ended: `Dirty` for a
    /// changed or untracked file, `Unpushed` for a commit no remote branch holds, `Clean` otherwise. A question git
    /// cannot answer is `Unknown`, which keeps. Every call is a read.
    pub fn checkout_answer(&self) -> crate::types::GitAnswer {
        use crate::types::GitAnswer;
        let Some(keys) = self.text(&["config", "--list", "--show-scope", "--name-only"]) else {
            return GitAnswer::Unknown;
        };
        if keys.lines().any(|l| {
            let (scope, key) = l.split_once('\t').unwrap_or((l, ""));
            (scope == "local" || scope == "worktree") && unsafe_key(key)
        }) {
            return GitAnswer::Unknown;
        }
        let Some(status) = self.text(&["status", "--porcelain", "-z", "--untracked-files=all"])
        else {
            return GitAnswer::Unknown;
        };
        if !status.is_empty() {
            return GitAnswer::Dirty;
        }
        match self
            .text(&[
                "rev-list",
                "--count",
                "--max-count=1",
                "--all",
                "--not",
                "--remotes",
            ])
            .and_then(|n| n.parse::<u32>().ok())
        {
            Some(0) => GitAnswer::Clean,
            Some(_) => GitAnswer::Unpushed,
            None => GitAnswer::Unknown,
        }
    }
}

#[cfg(test)]
mod checkout_tests {
    use super::*;
    use crate::types::GitAnswer;

    fn git(dir: &std::path::Path, args: &[&str]) {
        let ok = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .arg("-C")
            .arg(dir)
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(ok, "git {args:?}");
    }

    #[test]
    fn a_checkout_is_dirty_with_a_new_file_unpushed_with_a_local_commit_and_clean_once_a_remote_holds_it(
    ) {
        let dir = std::env::temp_dir().join(format!("sj-gitcli-checkout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q"]);
        let cli = GitCli::new(&dir.to_string_lossy());
        std::fs::write(dir.join("a"), "1").unwrap();
        assert_eq!(cli.checkout_answer(), GitAnswer::Dirty);
        git(&dir, &["add", "a"]);
        git(&dir, &["commit", "-q", "-m", "one"]);
        assert_eq!(cli.checkout_answer(), GitAnswer::Unpushed);
        git(&dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        assert_eq!(cli.checkout_answer(), GitAnswer::Clean);
        assert_eq!(
            GitCli::new("/sj-no-such-folder").checkout_answer(),
            GitAnswer::Unknown
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
