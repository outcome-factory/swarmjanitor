//! The loop's look: what the judge is told about the machine, read only as far as a question needs it.
//!
//! A process question needs the process list and the protected list, and nothing else. A folder question also needs the
//! working folder and the open files of every live process (`inUse`), and that read is the costly one (one call for
//! each open file: 4,700 calls, 28 to 35 ms on a Mac with 770 processes). So the files are read on demand, once for each
//! process, and kept under the process's pid and start time: a later question reads only the processes that are new or
//! whose reading is older than `FILES_TTL_MS`. A process that is gone is dropped. A turn that asks no folder question
//! reads no file at all.

use crate::judge::{judge_with, Look};
use crate::types::{Item, OwnerAnswer, ProcRef, Process, Verdict};
use std::collections::HashMap;
use std::path::PathBuf;

/// How long a reading of a process's files is used again. A file a process opens later is seen after this long at most.
pub const FILES_TTL_MS: i64 = 60_000;

/// What one process holds: `None` is a part that could not be read (another owner's process, or one that is gone).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProcFiles {
    pub cwd: Option<String>,
    pub open: Option<Vec<String>>,
}

/// What a process question found over the candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Judged {
    pub asked: usize,
    pub kept: usize,
}

/// (listens on a TCP port, holds a live connection) of each process.
pub type TcpStates = HashMap<i32, (bool, bool)>;

/// The three kernel readings of the rules, each a function so a test can plant what the kernel would show.
#[derive(Clone, Copy)]
pub struct Readers {
    /// (listens on a TCP port, holds a live connection), for each process given.
    pub tcp: fn(&[Process]) -> TcpStates,
    /// The session marks of each process given that has any.
    pub marks: fn(&[Process]) -> HashMap<i32, crate::owners::SessionMarks>,
    /// The pids of the jobs launchd itself lists as running (`launchctl list`); `None` when it cannot be asked or
    /// lists none, and then every process is kept.
    pub launchd: fn(&[Process]) -> Option<std::collections::HashSet<i32>>,
    /// The open sockets and pipes of each process given; a process the kernel refuses is not in the answer.
    pub open_files: fn(&[Process]) -> HashMap<i32, Vec<crate::shapes::OpenFile>>,
    /// The Mac's memory in MB; `None` when it cannot be read.
    pub total_mb: fn() -> Option<f64>,
    /// The working folder of a process; `None` when it cannot be read.
    pub cwd: fn(i32) -> Option<String>,
    /// What git says of the checkout at a path (unsaved work).
    pub git: fn(&str) -> crate::types::GitAnswer,
    /// The pids among those given that listen on a port or a local socket (a program that serves others).
    pub listening: fn(&[Process]) -> std::collections::HashSet<i32>,
}

fn checkout_git(path: &str) -> crate::types::GitAnswer {
    crate::gitcli::GitCli::new(path).checkout_answer()
}

/// Asks launchd for its running jobs. The label in a process's environment cannot tell a job from a leftover it
/// started (children inherit it), so the list is read, by the starter that stops a late command. No answer or an
/// empty one is `None`.
fn running_jobs(_: &[Process]) -> Option<std::collections::HashSet<i32>> {
    let text = crate::owners::command::run_command(
        &["/bin/launchctl".to_string()],
        "list",
        "",
        crate::owners::command::TIMEOUT,
    )
    .ok()?;
    jobs_from_text(&text)
}

/// The jobs in `launchctl list` text; an empty list is no answer (a real Mac always runs some).
pub fn jobs_from_text(text: &str) -> Option<std::collections::HashSet<i32>> {
    Some(crate::launchd::parse_job_pids(text)).filter(|jobs| !jobs.is_empty())
}

impl Default for Readers {
    fn default() -> Self {
        Readers {
            tcp: crate::listeners::tcp_states,
            marks: crate::owners::session_marks,
            launchd: running_jobs,
            open_files: crate::openfiles::open_files,
            total_mb: || crate::sys::total_memory_bytes().map(|b| b as f64 / 1_048_576.0),
            cwd: |pid| read_proc_files(pid).cwd,
            git: checkout_git,
            listening: crate::listeners::listener_pids,
        }
    }
}

pub struct LookSource {
    readers: Readers,
    /// Boards already read; with none given the loop reads the boards `settings.json` names.
    fixed_boards: Option<Vec<crate::owners::board::Board>>,
    facts: Option<PathBuf>,
    uid: u32,
    home: Option<String>,
    /// A fixed time for the rules (a test gives one); the clock when none.
    now_at: Option<i64>,
    /// The folders a headless browser's profile lives under.
    temp_roots: Vec<String>,
    /// The user's never-touch lists could not be read (no settings read yet, or a file that cannot be parsed). Unknown
    /// counts as true, and the rules that read a list then keep every process.
    never_touch_set: bool,
    /// The user's `rules.json`, when a settings folder was given; `rules_unreadable` when that file cannot be read.
    conf: crate::ruleread::RuleConf,
    rules_unreadable: bool,
    /// The apps to quit and the run caps the owner listed (`virama.rs`); empty until a settings folder is given.
    virama: crate::virama::Conf,
    /// The boards `settings.json` names; their records are read when a rule needs them.
    boards: Vec<crate::settings::BoardSetting>,
    /// (memory hot, CPU hot), given by the loop each turn; `None` until it is.
    heat: Option<(bool, bool)>,
    /// When memory pressure became critical, in ms, while it is; given by the loop each turn.
    critical_since: Option<i64>,
    quiet: std::cell::RefCell<crate::ruleread::Quiet>,
    seen: HashMap<(i32, i64), (i64, ProcFiles)>,
    /// Processes whose files were read, in all.
    pub files_read: u64,
}

/// The `name` of each entry of the `protected` list of `facts.json`; `None` when it cannot be read.
pub fn read_protected(text: &str) -> Option<Vec<String>> {
    let j = crate::json::parse(text)?;
    let crate::json::Json::Arr(list) = j.get("protected")? else {
        return None;
    };
    Some(
        list.iter()
            .filter_map(|e| e.get("name").and_then(|n| n.as_str()).map(String::from))
            .collect(),
    )
}

/// One bulk pattern as the text of a list of one entry.
fn serde_list(pattern: &str) -> String {
    format!("[{}]", crate::json::Json::Str(pattern.to_string()).render())
}

fn default_temp_roots() -> Vec<String> {
    let mut roots: Vec<String> = ["/tmp", "/private/tmp", "/private/var/folders"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    if let Ok(t) = std::env::var("TMPDIR") {
        roots.push(t.trim_end_matches('/').to_string());
    }
    roots
}

fn refs(all: &[Process]) -> Vec<ProcRef> {
    all.iter()
        .map(|p| ProcRef {
            pid: p.pid,
            ppid: p.ppid,
            uid: p.uid,
            command: p.command.clone(),
            started_ms: p.started_ms,
        })
        .collect()
}

impl LookSource {
    /// `facts` is the `facts.json` that holds the protected list; with none, the list is unread and the judge keeps.
    pub fn new(facts: Option<PathBuf>, uid: u32) -> Self {
        LookSource {
            readers: Readers::default(),
            fixed_boards: None,
            facts,
            uid,
            home: None,
            now_at: None,
            temp_roots: default_temp_roots(),
            never_touch_set: true,
            conf: crate::ruleread::RuleConf::default(),
            rules_unreadable: false,
            virama: crate::virama::Conf::default(),
            boards: Vec::new(),
            heat: None,
            critical_since: None,
            quiet: Default::default(),
            seen: HashMap::new(),
            files_read: 0,
        }
    }

    /// The clock the rules read, and the folders a headless browser's profile lives under.
    pub fn with_clock(mut self, now_ms: i64, temp_roots: Vec<String>) -> Self {
        self.now_at = Some(now_ms);
        self.temp_roots = temp_roots;
        self
    }

    /// The user's settings: `rules.json` of `dir` (switches, marks, protected apps) and the boards `settings.json`
    /// names. A `rules.json` that cannot be read leaves every process rule asking nothing.
    pub fn with_settings(
        mut self,
        dir: &std::path::Path,
        boards: Vec<crate::settings::BoardSetting>,
    ) -> Self {
        match crate::ruleread::read_conf(dir) {
            Some(c) => {
                self.never_touch_set = false;
                self.conf = c;
            }
            None => self.rules_unreadable = true,
        }
        self.boards = boards;
        self.virama = crate::virama::read_conf(dir);
        self
    }

    /// The apps the owner listed to quit, and the run caps.
    pub fn virama_conf(&self) -> &crate::virama::Conf {
        &self.virama
    }

    /// The runs of each capped kind in `all`: a run is a process whose command matches the kind's pattern and the tree
    /// under it. The never-touch and lock lists of `pause-bulk-work` keep a run from being paused; a run a person
    /// watches is not told apart (the owner named the kind).
    pub fn cap_runs(&self, all: &[Process]) -> Vec<crate::virama::CapRun> {
        let own = std::process::id() as i32;
        let mine: Vec<Process> = all.iter().filter(|p| p.uid == self.uid).cloned().collect();
        let mut out = Vec::new();
        for (kind, cap) in &self.virama.kind_caps {
            let mut marks = self
                .conf
                .bulk
                .get("pause-bulk-work")
                .cloned()
                .unwrap_or_default();
            marks.bulk = serde_list(kind);
            let Some(lists) = crate::bulk::Lists::read(&marks) else {
                continue;
            };
            let mut look = crate::rulejudge::Look {
                self_pid: Some(own),
                ..Default::default()
            };
            for pid in crate::bulk::lower_only_pids(&marks, &mine) {
                if let Some(dir) = (self.readers.cwd)(pid) {
                    look.cwds.insert(pid, dir);
                }
            }
            for r in crate::bulk::runs(&mine, &lists, &look) {
                out.push(crate::virama::CapRun {
                    kind: kind.clone(),
                    cap: *cap,
                    root: r.root,
                    started_ms: r.started_ms,
                    procs: r.procs,
                    pausable: r.pausable,
                });
            }
        }
        out
    }

    /// Other kernel readers than the real ones (a test plants what they would show).
    pub fn with_readers(mut self, readers: Readers) -> Self {
        self.readers = readers;
        self
    }

    /// Boards already read, in place of the boards `settings.json` names.
    pub fn with_boards(mut self, boards: Vec<crate::owners::board::Board>) -> Self {
        self.fixed_boards = Some(boards);
        self
    }

    /// As `with_boards`, for a look already made.
    pub fn set_boards(&mut self, boards: Vec<crate::owners::board::Board>) {
        self.fixed_boards = Some(boards);
    }

    /// Moves the clock the rules read to `now_ms` (a test gives one).
    pub fn set_clock(&mut self, now_ms: i64) {
        self.now_at = Some(now_ms);
    }

    /// The heat the watch found this turn: (memory hot, CPU hot).
    pub fn set_heat(&mut self, mem_hot: bool, cpu_hot: bool) {
        self.heat = Some((mem_hot, cpu_hot));
    }

    /// When memory pressure became critical (`None` when it is not): `runaway-agent-command` waits on it.
    pub fn set_critical_since(&mut self, since: Option<i64>) {
        self.critical_since = since;
    }

    /// Says whether the user's never-touch lists cannot be read (every process is then never touched).
    pub fn with_never_touch_set(mut self, set: bool) -> Self {
        self.never_touch_set = set;
        self
    }

    /// The user's home folder, which the protected entries of an Applications folder need. With none, the protected
    /// list stays unread and the judge keeps.
    pub fn with_home(mut self, home: Option<String>) -> Self {
        self.home = home.filter(|h| !h.is_empty());
        self
    }

    /// The protected list: the command line of every process a shipped entry of `facts.json` covers (`protect`),
    /// read from the process list the question already holds. `None` when `facts.json` or the home folder is not known.
    fn protected(&self, procs: &[ProcRef]) -> Option<Vec<String>> {
        let text = std::fs::read_to_string(self.facts.as_ref()?).ok()?;
        read_protected(&text)?;
        Some(crate::protect::protected_commands(
            procs,
            self.home.as_deref()?,
        ))
    }

    /// The look for a process question: the process list and the protected list. No file is read.
    pub fn process_look(&self, all: &[Process]) -> Look {
        let procs = refs(all);
        Look {
            read: true,
            user_id: self.uid,
            protected: self.protected(&procs),
            home: self.home.clone(),
            procs: Some(procs),
            ..Look::default()
        }
    }

    /// Asks the judge about each candidate process. The candidates are part of `all`, which the look takes over.
    pub fn judge_processes(&self, candidates: &[Process], all: Vec<Process>) -> Judged {
        self.judge_processes_with(
            candidates,
            all,
            &mut |_| OwnerAnswer::Unknown,
            &mut |_, _| {},
        )
    }

    /// As `judge_processes`, with the owner of each candidate given by `owner` and each verdict handed to `act` (which
    /// ends or holds the process, or leaves it).
    pub fn judge_processes_with(
        &self,
        candidates: &[Process],
        all: Vec<Process>,
        owner: &mut dyn FnMut(&Process) -> OwnerAnswer,
        act: &mut dyn FnMut(&Process, &Verdict),
    ) -> Judged {
        // The marks of the candidates, read from the kernel (no `ps` starts).
        let marks = crate::owners::session_marks(candidates);
        // What each process rule finds in the list, judged by that rule (`rulejudge::judge_process`, the rules of
        // `src/facts.json`). A process a rule names is judged by it and by nothing else; the rest of the candidates
        // are no rule's, and the judge below only names them (the act never ends one).
        let procs = refs(&all);
        let protected = self.protected(&procs);
        let mut out = Judged::default();
        let mut judged_pids: Vec<i32> = Vec::new();
        // A bulk rule may lower and then pause the same process; each rule acts once on a process.
        let mut bulk_done: Vec<(i32, &str)> = Vec::new();
        // The launchd jobs, asked once a look and only when a rule would act: a job launchd runs, and anything under
        // one, is kept by every rule (ending it only makes launchd start it again).
        let mut jobs: Option<Option<std::collections::HashSet<i32>>> = None;
        // A rule asks nothing while the lists it reads are unread: a part that cannot be read keeps.
        if !self.rules_unreadable {
            let (ctx, mut rule_look) = self.rule_inputs(&all, protected.clone());
            let mut hits = self.rule_hits(&all, &ctx);
            // What the hits need beyond the list: each one's ports (a dev server), quiet time and headless jobs.
            self.fill_for_hits(&mut rule_look, &hits, &all);
            let mut bulk_looks = HashMap::new();
            let first_bulk = hits.len();
            hits.extend(self.bulk_hits(&all, &rule_look, &mut bulk_looks));
            for (i, (rule, p)) in hits.iter().enumerate() {
                let bulk = i >= first_bulk;
                if judged_pids.contains(&p.pid) || (bulk && bulk_done.contains(&(p.pid, rule))) {
                    continue;
                }
                let look = bulk_looks.get(rule).unwrap_or(&rule_look);
                let mut v = crate::rulejudge::judge_process(rule, p, look);
                if v.is_keep() {
                    continue;
                }
                let jobs = jobs.get_or_insert_with(|| {
                    let mine: Vec<Process> =
                        all.iter().filter(|q| q.uid == self.uid).cloned().collect();
                    (self.readers.launchd)(&mine)
                });
                if let Some(why) = crate::launchd::job_keep(p, &all, jobs.as_ref()) {
                    v = Verdict::keep(why);
                }
                if v.is_keep() {
                    continue;
                }
                if bulk {
                    bulk_done.push((p.pid, rule));
                } else {
                    judged_pids.push(p.pid);
                }
                out.asked += 1;
                act(p, &v);
            }
        }
        let look = Look {
            read: true,
            user_id: self.uid,
            protected,
            home: self.home.clone(),
            procs: Some(procs),
            marks,
            ..Look::default()
        };
        for p in candidates {
            if judged_pids.contains(&p.pid) || bulk_done.iter().any(|(pid, _)| *pid == p.pid) {
                continue;
            }
            out.asked += 1;
            let verdict = judge_with(&Item::Process(p.clone(), owner(p)), &look);
            if verdict.is_keep() {
                out.kept += 1;
            } else {
                act(p, &verdict);
            }
        }
        out
    }

    /// The never-touch list of `rule`: the user's patterns, or every process when the lists cannot be read.
    fn never_for(&self, rule: &str) -> crate::bulk::NeverList {
        let mut list = self.conf.never_touch.get(rule).cloned().unwrap_or_default();
        list.unreadable |= self.never_touch_set;
        list
    }

    /// The processes each process rule finds in the list, as the rule's `find` does, with the rule's name. The bulk rules
    /// are found by `bulk_hits`.
    fn rule_hits(
        &self,
        all: &[Process],
        ctx: &crate::shapes::FindCtx,
    ) -> Vec<(&'static str, Process)> {
        let mut hits = Vec::new();
        for r in crate::rulejudge::rules()
            .iter()
            .filter(|r| !r.folder && !crate::ruleread::BULK_RULES.contains(&r.name.as_str()))
            .filter(|r| !self.conf.off.contains(&r.name))
        {
            let mut ctx = ctx.clone();
            ctx.never = self.never_for(&r.name);
            if let Some(m) = r.idle_minutes {
                ctx.idle_minutes = m;
            }
            for p in crate::shapes::find(&r.name, all, &ctx) {
                hits.push((r.name.as_str(), p));
            }
        }
        hits
    }

    /// The processes the three bulk rules find, each with the look that rule judges them by (its own lists, the heat,
    /// the listening programs and the working folders of git commands). A rule asks nothing while its bulk list is
    /// empty (the shipped state), while the heat is unread, or while no process matches the list.
    fn bulk_hits(
        &self,
        all: &[Process],
        base: &crate::rulejudge::Look,
        looks: &mut HashMap<&'static str, crate::rulejudge::Look>,
    ) -> Vec<(&'static str, Process)> {
        let Some((mem_hot, cpu_hot)) = self.heat else {
            return Vec::new();
        };
        let hot = mem_hot || cpu_hot;
        let own = std::process::id() as i32;
        let mine: Vec<Process> = all.iter().filter(|p| p.uid == self.uid).cloned().collect();
        let mut listening: Option<std::collections::HashSet<i32>> = None;
        let mut hits = Vec::new();
        for r in crate::rulejudge::rules()
            .iter()
            .filter(|r| crate::ruleread::BULK_RULES.contains(&r.name.as_str()))
            .filter(|r| !self.conf.off.contains(&r.name))
        {
            let resume = r.name == "resume-bulk-work";
            let marks = self.conf.bulk.get(&r.name).cloned().unwrap_or_default();
            if hot == resume || marks.bulk.trim().is_empty() || !crate::bulk::any_bulk(&marks, all)
            {
                continue;
            }
            let mut look = base.clone();
            look.heat = self.heat;
            look.self_pid = Some(own);
            look.skip_pids = std::iter::once(own)
                .chain(all.iter().filter(|p| p.ppid == own).map(|p| p.pid))
                .collect();
            // Which processes a person watches in a terminal is not read here: every process counts as watched, so a
            // run is paused only when the user's `pauseForeground` mark allows it.
            look.watched = all.iter().map(|p| p.pid).collect();
            if !resume {
                look.listening = Some(
                    listening
                        .get_or_insert_with(|| (self.readers.listening)(&mine))
                        .clone(),
                );
            }
            for pid in crate::bulk::lower_only_pids(&marks, all) {
                if let Some(dir) = (self.readers.cwd)(pid) {
                    look.cwds.insert(pid, dir);
                }
            }
            look.bulk_marks = Some(marks.clone());
            for p in crate::bulk::find(&r.name, all, &marks, &look) {
                hits.push((r.name.as_str(), p));
            }
            looks.insert(r.name.as_str(), look);
        }
        hits
    }

    fn now(&self) -> i64 {
        self.now_at.unwrap_or_else(crate::log::now_ms)
    }

    fn paths(&self) -> Option<crate::lookread::SessionPaths> {
        self.home
            .as_deref()
            .map(crate::lookread::SessionPaths::under)
    }

    /// The boards' records, read only when a process of the list is under a board's run folders. A board that cannot be
    /// read leaves the list empty, and the rules that need a board then keep.
    fn read_boards(
        &self,
        all: &[Process],
    ) -> (
        Vec<crate::owners::board::Board>,
        Option<std::rc::Rc<crate::owners::board::BoardOwner>>,
    ) {
        if let Some(b) = &self.fixed_boards {
            return (b.clone(), None);
        }
        let used = self.boards.iter().any(|b| {
            all.iter().any(|p| {
                p.command.contains(b.worktrees.trim_end_matches('/'))
                    || b.work
                        .as_deref()
                        .is_some_and(|w| p.command.contains(w.trim_end_matches('/')))
            })
        });
        if !used {
            return (Vec::new(), None);
        }
        // The records go into hashes as each row is read: the boards keep their folders and no row, so a look holds
        // the bytes of the hashes once, never of the rows, and no step copies them.
        let files: Vec<(&str, &str, Option<&str>)> = self
            .boards
            .iter()
            .map(|b| (b.db.as_str(), b.worktrees.as_str(), b.work.as_deref()))
            .collect();
        let Ok(owner) = crate::owners::board::BoardOwner::from_files(&files) else {
            return (Vec::new(), None);
        };
        let bare = self
            .boards
            .iter()
            .map(|b| crate::owners::board::Board {
                worktrees: b.worktrees.clone(),
                work: b.work.clone(),
                ..Default::default()
            })
            .collect();
        (bare, Some(std::rc::Rc::new(owner)))
    }

    /// What the rules' finds and the rule judge read. A part this loop does not read yet stays unread, and the rule
    /// keeps its item.
    fn rule_inputs(
        &self,
        all: &[Process],
        protected: Option<Vec<String>>,
    ) -> (crate::shapes::FindCtx, crate::rulejudge::Look) {
        let now = self.now();
        let (mem_hot, cpu_hot) = self.heat.unwrap_or((false, false));
        let mine: Vec<Process> = all.iter().filter(|p| p.uid == self.uid).cloned().collect();
        // The session marks and launchd jobs of `dead-test-runs`: read from the kernel, only when a test run is there.
        let (mut marks, mut launchd_pids) = (None, None);
        if mem_hot && all.iter().any(|p| p.command.contains(" --test")) {
            marks = Some((self.readers.marks)(&mine));
            launchd_pids = (self.readers.launchd)(&mine);
        }
        let jobs = self
            .paths()
            .and_then(|p| crate::owners::headless::jobs(&p.headless_dir));
        let (boards, board_owner) = self.read_boards(all);
        let hot = mem_hot || cpu_hot;
        let open_files = if hot && !self.conf.off.contains("idle-tool-servers") {
            self.tool_server_files(all)
        } else {
            None
        };
        let total_mb = self
            .critical_since
            .and_then(|_| (self.readers.total_mb)())
            .filter(|t| *t > 0.0);
        let ctx = crate::shapes::FindCtx {
            open_files,
            critical_since_ms: self.critical_since,
            total_mb,
            now_ms: now,
            temp_roots: self.temp_roots.clone(),
            boards: boards.clone(),
            headless_pids: jobs.iter().flat_map(|j| j.keys().copied()).collect(),
            hot: mem_hot || cpu_hot,
            mem_hot,
            marks: marks.clone(),
            launchd_pids: launchd_pids.clone(),
            ..crate::shapes::FindCtx::default()
        };
        let look = crate::rulejudge::Look {
            procs: protected.is_some().then(|| all.to_vec()),
            sessions_readable: jobs.is_some(),
            user_id: Some(self.uid),
            now_ms: now,
            cpu_hot,
            home: self.home.clone().unwrap_or_default(),
            user_apps: self.conf.user_apps.clone(),
            quiet_ms: self.quiet.borrow_mut().look(all, now),
            boards,
            board_owner,
            off: self.conf.off.clone(),
            never_touch_set: self.never_touch_set,
            never_lists: self.conf.never_touch.clone(),
            marks,
            launchd_pids,
            heat: self.heat,
            critical_since_ms: self.critical_since,
            total_mb,
            ..crate::rulejudge::Look::default()
        };
        (ctx, look)
    }

    /// What `runaway-agent-command` reads of each command found: the launchd jobs, its working folder and what git says of
    /// the checkout that folder is in. A part that cannot be read stays unread, and the rule then keeps the command.
    fn fill_for_runaway(
        &self,
        look: &mut crate::rulejudge::Look,
        hits: &[(&'static str, Process)],
        all: &[Process],
    ) {
        let found: Vec<&Process> = hits
            .iter()
            .filter(|(r, _)| *r == "runaway-agent-command")
            .map(|(_, p)| p)
            .collect();
        if found.is_empty() {
            return;
        }
        if look.launchd_pids.is_none() {
            let mine: Vec<Process> = all.iter().filter(|p| p.uid == self.uid).cloned().collect();
            look.launchd_pids = (self.readers.launchd)(&mine);
        }
        for p in found {
            let Some(cwd) = (self.readers.cwd)(p.pid) else {
                continue;
            };
            let mut at = std::path::PathBuf::from(&cwd);
            let checkout = loop {
                if at.join(".git").exists() {
                    break Some(at.to_string_lossy().to_string());
                }
                if !at.pop() {
                    break None;
                }
            };
            if let Some(c) = checkout {
                if !look.checkout_git.contains_key(&c) {
                    look.checkout_git.insert(c.clone(), (self.readers.git)(&c));
                }
            }
            look.cwds.insert(p.pid, cwd);
        }
    }

    /// The sockets and pipes of the tool servers' processes, read only while the Mac is hot and two tool servers share
    /// a command line (the one case `idle-tool-servers` can end a copy). `None` when not asked, which finds nothing.
    fn tool_server_files(
        &self,
        all: &[Process],
    ) -> Option<HashMap<i32, Vec<crate::shapes::OpenFile>>> {
        let servers = crate::shapes::tool_servers(all);
        let twins = servers.iter().any(|(p, _)| {
            servers
                .iter()
                .filter(|(q, _)| q.command == p.command)
                .count()
                > 1
        });
        if !twins {
            return None;
        }
        let mut pids = std::collections::HashSet::new();
        for (p, chain) in &servers {
            for q in crate::shapes::subtree(p, all).iter().chain(chain.iter()) {
                if q.uid == self.uid {
                    pids.insert(q.pid);
                }
            }
        }
        let list: Vec<Process> = all
            .iter()
            .filter(|q| pids.contains(&q.pid))
            .cloned()
            .collect();
        Some((self.readers.open_files)(&list))
    }

    /// The ports of each dev server found, and the headless jobs with how long each has been quiet.
    fn fill_for_hits(
        &self,
        look: &mut crate::rulejudge::Look,
        hits: &[(&'static str, Process)],
        all: &[Process],
    ) {
        self.fill_for_runaway(look, hits, all);
        let servers: Vec<Process> = hits
            .iter()
            .filter(|(r, p)| *r == "idle-dev-server" && p.uid == self.uid)
            .map(|(_, p)| p.clone())
            .collect();
        look.tcp = (self.readers.tcp)(&servers);
        if !hits.iter().any(|(r, _)| *r == "quiet-headless-job") {
            return;
        }
        let Some(paths) = self.paths() else { return };
        let Some(jobs) = crate::owners::headless::jobs(&paths.headless_dir) else {
            return;
        };
        for (_, p) in hits.iter().filter(|(r, _)| *r == "quiet-headless-job") {
            if let Some((id, cwd)) = jobs.get(&p.pid) {
                let quiet = crate::owners::headless::quiet_ms(
                    &paths.history_dir,
                    id,
                    cwd.as_deref(),
                    p.started_ms,
                    look.now_ms,
                );
                look.headless.insert(
                    p.pid,
                    crate::rulejudge::HeadlessJob {
                        cwd: cwd.clone(),
                        quiet_ms: quiet,
                    },
                );
            }
        }
    }

    /// The look for a folder question: the process look, and the working folders and open files of every process.
    /// `read` reads one process; it is called only for a process that is new or older than `FILES_TTL_MS`.
    pub fn folder_look(
        &mut self,
        all: &[Process],
        now_ms: i64,
        read: &mut dyn FnMut(i32) -> ProcFiles,
    ) -> Look {
        let live: std::collections::HashSet<(i32, i64)> =
            all.iter().map(|p| (p.pid, p.started_ms)).collect();
        self.seen.retain(|k, _| live.contains(k));
        for p in all {
            let key = (p.pid, p.started_ms);
            let fresh = self
                .seen
                .get(&key)
                .is_some_and(|(at, _)| now_ms - at < FILES_TTL_MS);
            if !fresh {
                self.files_read += 1;
                self.seen.insert(key, (now_ms, read(p.pid)));
            }
        }
        let (mut cwds, mut open, mut unreadable) = (Vec::new(), Vec::new(), false);
        for (_, f) in self.seen.values() {
            match &f.cwd {
                Some(c) => cwds.push(c.clone()),
                None => unreadable = true,
            }
            match &f.open {
                Some(o) => open.extend(o.iter().cloned()),
                None => unreadable = true,
            }
        }
        Look {
            now_ms,
            cwds: Some(cwds),
            open_paths: Some(open),
            unreadable_may_be_in: unreadable,
            ..self.process_look(all)
        }
    }
}

/// The files of one process on this system; a part that cannot be read is `None`. Off the Mac nothing is readable.
pub fn read_proc_files(pid: i32) -> ProcFiles {
    #[cfg(target_os = "macos")]
    {
        ProcFiles {
            cwd: crate::sys::procfiles::cwd(pid),
            open: crate::sys::procfiles::open_paths(pid),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        ProcFiles::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: i32, started: i64) -> Process {
        Process {
            pid,
            ppid: 1,
            uid: 501,
            started_ms: started,
            command: format!("cmd{pid}"),
            ..Process::default()
        }
    }

    #[test]
    fn the_protected_list_gives_the_name_of_each_entry() {
        let t =
            r#"{"rules":[],"protected":[{"name":"apps","app":"*"},{"name":"engine","tree":true}]}"#;
        assert_eq!(
            read_protected(t),
            Some(vec!["apps".to_string(), "engine".to_string()])
        );
        assert_eq!(read_protected("{}"), None);
        assert_eq!(read_protected("nope"), None);
    }

    #[test]
    fn a_process_question_reads_no_file_and_keeps_when_the_protected_list_is_unread() {
        let src = LookSource::new(None, 501);
        let all = vec![proc(10, 1), proc(11, 1)];
        let j = src.judge_processes(&all, all.clone());
        assert_eq!(j, Judged { asked: 2, kept: 2 });
        assert_eq!(src.files_read, 0);
    }

    #[test]
    fn the_look_holds_the_home_and_the_command_lines_a_shipped_entry_protects() {
        let dir = std::env::temp_dir().join(format!("sj-lookloop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let facts = dir.join("facts.json");
        std::fs::write(&facts, r#"{"protected":[{"name":"apps","app":"*"}]}"#).unwrap();
        let src = LookSource::new(Some(facts), 501).with_home(Some("/h".into()));
        let mut app = proc(10, 1);
        app.command = "/Applications/Notes.app/Contents/MacOS/Notes".into();
        let all = vec![app.clone(), proc(11, 1)];
        let look = src.process_look(&all);
        assert_eq!(look.home.as_deref(), Some("/h"));
        assert_eq!(look.protected, Some(vec![app.command.clone()]));
        // Without a home folder the list stays unread and the judge keeps.
        let none = LookSource::new(src.facts.clone(), 501).process_look(&all);
        assert_eq!(none.protected, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_question_reads_only_new_or_old_processes() {
        let mut src = LookSource::new(None, 501);
        let mut asked = Vec::new();
        let mut read = |pid: i32| {
            asked.push(pid);
            ProcFiles {
                cwd: Some(format!("/w/{pid}")),
                open: Some(vec![format!("/o/{pid}/f")]),
            }
        };
        let mut all = vec![proc(10, 1), proc(11, 1)];
        let first = src.folder_look(&all, 1_000, &mut read);
        assert_eq!(first.cwds.as_ref().unwrap().len(), 2);
        assert!(!first.unreadable_may_be_in);
        // Within the time, with one new process: only the new one is read.
        all.push(proc(12, 5));
        let second = src.folder_look(&all, 2_000, &mut read);
        assert_eq!(second.open_paths.as_ref().unwrap().len(), 3);
        // A pid that came back with another start time is a new process; one that left is dropped.
        all = vec![proc(10, 9), proc(12, 5)];
        let third = src.folder_look(&all, 3_000, &mut read);
        assert_eq!(third.cwds.as_ref().unwrap().len(), 2);
        // After the time, every process is read again.
        let _ = src.folder_look(&all, 3_000 + FILES_TTL_MS, &mut read);
        assert_eq!(asked, vec![10, 11, 12, 10, 10, 12]);
        assert_eq!(src.files_read, 6);
    }

    #[test]
    fn a_part_that_cannot_be_read_marks_the_look_unreadable() {
        let mut src = LookSource::new(None, 501);
        let mut read = |pid: i32| {
            if pid == 10 {
                ProcFiles::default()
            } else {
                ProcFiles {
                    cwd: Some("/w".into()),
                    open: Some(vec![]),
                }
            }
        };
        let all = vec![proc(10, 1), proc(11, 1)];
        let look = src.folder_look(&all, 0, &mut read);
        assert!(look.unreadable_may_be_in);
        assert_eq!(look.cwds.unwrap(), vec!["/w".to_string()]);
    }
}
