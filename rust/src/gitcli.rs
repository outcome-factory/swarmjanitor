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
    /// objects, no half-done operation and no lock. A remote that is a folder on this disk saves nothing. Every
    /// question that git cannot answer keeps the clone. `lent`: another clone borrows its objects.
    pub fn clone_keep(&self, lent: bool) -> Option<String> {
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
        let hosted = |l: &str| {
            l.split_once(' ')
                .is_some_and(|(_, u)| is_host_remote(u.trim()))
        };
        if !urls.lines().any(hosted) {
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
            shas.extend(
                refs.lines()
                    .filter(|s| {
                        (40..=64).contains(&s.len())
                            && s.bytes()
                                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    })
                    .map(String::from),
            );
        }
        let mut args = vec![
            "rev-list",
            "--count",
            "--max-count=1",
            "--all",
            "HEAD",
            "--not",
        ];
        args.extend(shas.iter().map(String::as_str));
        match self.text(&args).and_then(|n| n.parse::<u32>().ok()) {
            Some(0) => None,
            _ => some(missing),
        }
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
