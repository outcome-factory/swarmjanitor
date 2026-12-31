//! The folder rules whose items the walk does not list on its own: idle-node-modules, rebuildable-folders, dev-caches,
//! uv-cache-entries, chrome-copies, playwright-browsers, module-caches, test-folders,
//! closed-ticket-folders and finished-board-runs. Each walk finds their items and asks their judges; a `Remove` goes
//! through the same act as every other folder. The two board rules are only found here: the loop judges them with its
//! owner readers (`BOARD_RULES`).

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use crate::foldrules::{
    find_chrome_copies, find_closed_ticket_folders, find_dev_caches, find_finished_board_runs,
    find_module_caches, find_playwright_builds, find_test_folders, find_uv_entries,
    judge_chrome_copy, judge_dev_cache, judge_module_cache, judge_playwright_build,
    judge_test_folder, judge_uv_entry, DevCache, ModuleCache, PlaywrightBuild, TestFolder, UvEntry,
};
use crate::gitcli::GitCli;
use crate::judge::{in_use, lock_inside, never_reached, Look, COULD_NOT_FINISH};
use crate::repofolders::{
    judge_idle_node_modules, judge_rebuildable_folder, keeps_unread, rebuildable_folders, roots_of,
    scan_repos, GitFacts, Rebuildable,
};
use crate::types::Verdict;

const IDLE_NM: &str = "idle-node-modules";
const REBUILDABLE: &str = "rebuildable-folders";
const DEV: &str = "dev-caches";
const UV: &str = "uv-cache-entries";
const CHROME: &str = "chrome-copies";
const PLAYWRIGHT: &str = "playwright-browsers";
const MODULES: &str = "module-caches";
const TESTS: &str = "test-folders";
const TICKETS: &str = "closed-ticket-folders";
const RUNS: &str = "finished-board-runs";

/// The rules of a board's folders. Node asks them the owner questions, so the loop's folder judge answers them with its
/// owner readers; `Extras::judge` says nothing of them.
pub const BOARD_RULES: [&str; 2] = [TICKETS, RUNS];

/// The developer caches under the home folder (`devCacheDirs` of `src/platform/darwin.mjs`), without Go's module cache:
/// only `go clean -modcache` may clear that one.
const DEV_CACHES: [&str; 10] = [
    ".npm/_cacache",
    ".npm/_npx",
    ".cache/pre-commit",
    ".cache/gh",
    "Library/Caches/go-build",
    "Library/Caches/org.swift.swiftpm",
    "Library/Developer/Xcode/DerivedData",
    "Library/Caches/Google/Chrome",
    // Only the hub: the folder above it holds the login token.
    ".cache/huggingface/hub",
    "Library/Caches/Homebrew",
];

enum Extra {
    Rebuild(Box<Rebuildable>),
    Dev(DevCache),
    Uv(UvEntry),
    Chrome,
    Playwright(Box<PlaywrightBuild>),
    Module(Box<ModuleCache>),
    Test(TestFolder),
}

/// The items of the last search, by path and rule: one folder can be the item of more than one rule.
#[derive(Default)]
pub struct Extras {
    items: HashMap<String, Vec<(&'static str, Extra)>>,
    /// The rules that were on at the last search.
    on: HashSet<String>,
}

/// What a search needs to know.
pub struct Sources<'a> {
    pub home: &'a str,
    pub registry: &'a str,
    /// The `repoRoots` mark.
    pub repo_roots: &'a str,
    pub uid: u32,
    /// The names of the rules that are on.
    pub on: HashSet<String>,
    /// The `testDirs` and `moduleCacheDirs` marks: folders split on ":".
    pub test_dirs: &'a str,
    pub module_dirs: &'a str,
    /// The folder of Playwright's browsers (`platform.playwrightRoot`).
    pub playwright_root: Option<String>,
    /// The boards' folders of ticket folders and of run folders, and whether a board's records name a path.
    pub works: Vec<String>,
    pub worktrees: Vec<String>,
    pub names_run: &'a dyn Fn(&str) -> bool,
}

/// The folders a string mark lists (`listed` of `src/rebuildables.mjs`).
fn listed(mark: &str) -> Vec<String> {
    mark.split(':')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

impl Extras {
    /// Finds the items again and gives each path with the rule it is asked under.
    pub fn find(&mut self, s: &Sources, look: &Look) -> Vec<(String, &'static str)> {
        self.items.clear();
        self.on = s.on.clone();
        let mut out = Vec::new();
        let on = |r: &str| s.on.contains(r);
        let module_dirs = listed(s.module_dirs);
        let modules = on(MODULES) && !module_dirs.is_empty();
        // One search of the repositories for every rule that needs them.
        let scan = if on(IDLE_NM) || on(REBUILDABLE) || on(PLAYWRIGHT) || modules {
            scan_repos(s.registry, roots_of(s.repo_roots), s.home)
        } else {
            Default::default()
        };
        let repo_paths = || {
            let mut paths: Vec<String> = Vec::new();
            for r in scan.repos.iter().chain(scan.code_repos.iter()) {
                for rec in &r.records {
                    if !paths.contains(&rec.path) {
                        paths.push(rec.path.clone());
                    }
                }
            }
            paths
        };
        if on(IDLE_NM) || on(REBUILDABLE) {
            for r in rebuildable_folders(
                &scan,
                &["node_modules", ".build"],
                &["node_modules", "swift", "cachedir"],
            ) {
                let rule = if r.name == "node_modules" && on(IDLE_NM) {
                    IDLE_NM
                } else if on(REBUILDABLE) {
                    REBUILDABLE
                } else {
                    continue;
                };
                self.add(&mut out, r.path.clone(), rule, Extra::Rebuild(Box::new(r)));
            }
        }
        if on(DEV) {
            let dirs: Vec<String> = DEV_CACHES
                .iter()
                .map(|d| format!("{}/{d}", s.home))
                .collect();
            for c in find_dev_caches(&dirs, None, None, s.uid) {
                self.add(&mut out, c.path.clone(), DEV, Extra::Dev(c));
            }
        }
        if on(UV) {
            // The cache lock is held when some process has it open; no program is started to ask.
            let dir =
                std::env::var("UV_CACHE_DIR").unwrap_or_else(|_| format!("{}/.cache/uv", s.home));
            let lock = format!("{dir}/.lock");
            let held = look.open_paths.as_ref().is_some_and(|o| o.contains(&lock));
            let holders: &[i32] = if held { &[1] } else { &[] };
            let procs = look.procs.as_deref().unwrap_or(&[]);
            for e in find_uv_entries(&dir, Some(holders), procs) {
                self.add(&mut out, e.path.clone(), UV, Extra::Uv(e));
            }
        }
        if on(CHROME) {
            let temp = std::env::temp_dir();
            if let Some(folders) = temp.parent() {
                let roots: Vec<String> = ["com.google.Chrome", "org.chromium.Chromium"]
                    .iter()
                    .map(|n| format!("{}/X/{n}.code_sign_clone", folders.display()))
                    .collect();
                let shape = |p: &str| p.starts_with("/private/var/folders/");
                for p in find_chrome_copies(&roots, &shape, s.uid) {
                    self.add(&mut out, p, CHROME, Extra::Chrome);
                }
            }
        }
        if on(PLAYWRIGHT) {
            let needs: Vec<String> = repo_paths()
                .iter()
                .map(|p| format!("{p}/node_modules/playwright-core"))
                .collect();
            for b in find_playwright_builds(s.playwright_root.as_deref(), &needs) {
                let path = b.path.clone();
                self.add(&mut out, path, PLAYWRIGHT, Extra::Playwright(Box::new(b)));
            }
        }
        if modules {
            for c in find_module_caches(&module_dirs, &repo_paths()) {
                let path = c.path.clone();
                self.add(&mut out, path, MODULES, Extra::Module(Box::new(c)));
            }
        }
        if on(TESTS) {
            for t in find_test_folders(&listed(s.test_dirs)) {
                self.add(&mut out, t.path.clone(), TESTS, Extra::Test(t));
            }
        }
        if on(TICKETS) {
            for p in find_closed_ticket_folders(&s.works) {
                out.push((p, TICKETS));
            }
        }
        if on(RUNS) {
            for p in find_finished_board_runs(&s.worktrees, s.names_run) {
                out.push((p, RUNS));
            }
        }
        out
    }

    fn add(
        &mut self,
        out: &mut Vec<(String, &'static str)>,
        path: String,
        rule: &'static str,
        item: Extra,
    ) {
        out.push((path.clone(), rule));
        self.items.entry(path).or_default().push((rule, item));
    }

    /// The verdict for `path`, or `None` when it is no item of the last search.
    pub fn judge(&self, path: &str, look: &Look) -> Option<Verdict> {
        let (rule, _) = self.items.get(path)?.first()?;
        self.judge_as(path, rule, look)
    }

    /// As `judge`, for the item `rule` found: a path can be the item of more than one rule.
    pub fn judge_as(&self, path: &str, rule: &str, look: &Look) -> Option<Verdict> {
        let (rule, item) = self.items.get(path)?.iter().find(|(r, _)| *r == rule)?;
        // What no rule touches comes first, as in Node: Claude's session history, app data, Downloads and the Trash.
        if let Some(name) = never_reached(path, &look.never_reached) {
            return Some(Verdict::Keep(format!("no rule reaches {name}")));
        }
        if look.protected.as_ref().is_none_or(|list| {
            list.iter()
                .any(|p| crate::liveness::within(path, p.trim_end_matches('/')))
        }) {
            return Some(Verdict::keep(
                "it is on the protected list, or the list could not be read",
            ));
        }
        if matches!(*rule, PLAYWRIGHT | MODULES | TESTS) {
            if let Some(why) = held(path, look) {
                return Some(Verdict::keep(why));
            }
        }
        Some(match item {
            Extra::Playwright(b) => judge_playwright_build(b, look),
            Extra::Module(c) => judge_module_cache(c, look),
            // A test folder that is itself a checkout may hold work no remote has.
            Extra::Test(t) if Path::new(&t.path).join(".git").symlink_metadata().is_ok() => {
                Verdict::keep("it is a git checkout, not a spare folder")
            }
            Extra::Test(t) => judge_test_folder(t, look),
            Extra::Dev(c) => judge_dev_cache(c, look),
            Extra::Uv(e) => judge_uv_entry(e, look),
            Extra::Chrome => judge_chrome_copy(path, look),
            Extra::Rebuild(r) => judge_rebuildable(r, look, self.on.contains(REBUILDABLE)),
        })
    }
}

/// The guards of every folder the engine removes that the kind's own checks do not ask: another user's folder, a lock
/// held inside, a process inside, a file open inside or a command line that names it.
fn held(path: &str, look: &Look) -> Option<&'static str> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.uid() != look.user_id => return Some("owned by another user"),
        Ok(_) => {}
        Err(_) => return Some(COULD_NOT_FINISH),
    }
    if let Some(why) = in_use(path, look) {
        return Some(why);
    }
    match lock_inside(path) {
        Ok(why) => why,
        Err(()) => Some(COULD_NOT_FINISH),
    }
}

/// `fallback`: rebuildable-folders is on, so a `node_modules` the idle rule keeps is asked of its judge too.
fn judge_rebuildable(r: &Rebuildable, look: &Look, fallback: bool) -> Verdict {
    let ask = |git: &GitFacts, read: bool| {
        let folder = || match read {
            true => judge_rebuildable_folder(r, git, look),
            false => keeps_unread(r, git, look, false),
        };
        if r.name != "node_modules" {
            return folder();
        }
        let idle = match read {
            true => judge_idle_node_modules(r, git, look),
            false => keeps_unread(r, git, look, true),
        };
        match idle {
            Verdict::Remove(why) => Verdict::Remove(why),
            keep if r.deep.is_some() || !fallback => keep,
            _ => folder(),
        }
    };
    // Asked first as if git agreed to everything: a keep then needs no git, so no program starts for it.
    let agreed = GitFacts {
        clean: Some(true),
        head_held: Some(true),
        ignored: Some(true),
        tracked: Some(false),
        files_committed: Some(true),
        pushed_commit: None,
    };
    // That first question reads no folder through: the read is made once, after git, just before a removal.
    match ask(&agreed, false) {
        Verdict::Remove(_) => ask(&git_facts(r), true),
        keep => keep,
    }
}

/// What git says of one rebuildable folder.
fn git_facts(r: &Rebuildable) -> GitFacts {
    let rel = r
        .path
        .strip_prefix(&format!("{}/", r.wt))
        .unwrap_or(&r.path);
    let git = GitCli::new(&r.wt);
    // A deep folder is proven by the package files beside it; a top-level one by the checkout's.
    let dir = match r.deep {
        Some(_) => Path::new(&r.path)
            .parent()
            .map_or_else(|| r.wt.clone(), |p| p.to_string_lossy().into_owned()),
        None => r.wt.clone(),
    };
    let lock = crate::foldrules::LOCKFILES
        .iter()
        .find(|f| Path::new(&dir).join(f).exists())
        .copied()
        .unwrap_or("no-lockfile");
    let files: Vec<&str> = match (r.deep.as_deref(), r.name.as_str()) {
        (Some("node_modules"), _) | (None, "node_modules") => vec!["package.json", lock],
        (Some("swift"), _) => vec!["Package.swift"],
        (Some(_), _) => vec![],
        (None, _) => vec!["Package.swift", "Package.resolved"],
    };
    GitFacts {
        clean: git.clean(),
        head_held: None,
        ignored: Some(git.ignored(rel)),
        tracked: git.tracked(rel),
        files_committed: Some(GitCli::new(&dir).committed(&files)),
        pushed_commit: None,
    }
}
