//! The acts of `src/act.mjs`, each aimed at the exact item the judge decided: end a process, remove a folder, pause,
//! slow, lower and resume a process. Every act runs through `Acts`, which takes the engine lease and does the act only
//! while `settings.json` names "rust" at that moment (`engineswitch.rs`), so with the setting at "node" none runs.
//!
//!   end        by its id and start time: an id the system gave to another process since is never signalled. It is
//!              asked to stop (SIGTERM); one still the same process after 10 seconds is force-ended (SIGKILL).
//!   remove     only while the folder is the one judged (same print), and a fresh check still lets it go.
//!   pause...   a process by its id and start time: SIGSTOP, background priority, lowest priority, SIGCONT and normal.
//!
//! The system is a trait (`Os`), so a test gives a fake and ends no real process but its own children.

use crate::engineswitch::{touch_lease, with_lease, Engine, Refused, LEASE_WAIT};
use crate::sys::{self, Priority, Sent};
use crate::types::Process;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a process may ignore the stop before it is force-ended.
pub const STOP_WAIT_MS: u64 = 10_000;
const POLL_MS: u64 = 250;
/// How often a folder removal renews the act lease, so a very large folder never leaves it stale.
const RENEW_EVERY: Duration = Duration::from_secs(3);
const SIGTERM: i32 = 15;
const SIGKILL: i32 = 9;
const SIGSTOP: i32 = 17;
const SIGCONT: i32 = 19;
const GONE: &str = "its id now belongs to another process, or it is gone";

/// One process as judged: its id and the start time of the reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub pid: i32,
    pub started_ms: i64,
    /// The holds it was under when judged (`resume` of a slowed process also gives it normal priority).
    pub was: Vec<String>,
}

/// What the acts ask of the system.
pub trait Os {
    /// A fresh process list; `None` when it cannot be read.
    fn processes(&mut self) -> Option<Vec<Process>>;
    fn signal(&mut self, pid: i32, sig: i32) -> Sent;
    fn priority(&mut self, pid: i32, how: Priority) -> Sent;
    fn alive(&mut self, pid: i32) -> bool;
    fn sleep(&mut self, ms: u64);
    /// `(cpu_ms, footprint_kb)` of one process now; `None` when it cannot be read.
    fn usage(&mut self, _pid: i32) -> Option<(u64, u64)> {
        None
    }
    /// Asks the open app `name` to quit; `false` when it was not asked or refused.
    fn quit_app(&mut self, _name: &str) -> bool {
        false
    }
}

/// The real system.
pub struct RealOs;

impl Os for RealOs {
    fn processes(&mut self) -> Option<Vec<Process>> {
        let list = crate::readings::processes_where(&|_| true);
        (!list.is_empty()).then_some(list)
    }
    fn signal(&mut self, pid: i32, sig: i32) -> Sent {
        sys::send_signal(pid, sig)
    }
    fn priority(&mut self, pid: i32, how: Priority) -> Sent {
        sys::set_priority(pid, how)
    }
    fn alive(&mut self, pid: i32) -> bool {
        sys::signal_alive(pid)
    }
    fn sleep(&mut self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
    fn usage(&mut self, pid: i32) -> Option<(u64, u64)> {
        sys::pid_cpu_footprint(pid)
    }
    fn quit_app(&mut self, name: &str) -> bool {
        crate::notify::quit_app(name)
    }
}

/// How an end came out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    Stopped,
    Forced,
    No(String),
}

/// Whether the id still belongs to the process: `None` when the list cannot be read, which proves neither.
fn same_known(os: &mut dyn Os, t: &Target) -> Option<bool> {
    os.processes().map(|l| {
        l.iter()
            .any(|p| p.pid == t.pid && p.started_ms == t.started_ms)
    })
}

fn same(os: &mut dyn Os, t: &Target) -> bool {
    same_known(os, t) == Some(true)
}

const UNREAD: &str = "the process list could not be read";

/// Ends the process `t` while its id still belongs to it.
fn end_process(os: &mut dyn Os, t: &Target, wait_ms: u64, poll_ms: u64) -> Ended {
    match same_known(os, t) {
        None => return Ended::No(UNREAD.to_string()),
        Some(false) => return Ended::No(GONE.to_string()),
        Some(true) => {}
    }
    match os.signal(t.pid, SIGTERM) {
        Sent::Gone => return Ended::Stopped,
        Sent::Refused(e) => return Ended::No(format!("the system refused the stop (error {e})")),
        Sent::Sent => {}
    }
    let mut waited = 0;
    while waited < wait_ms {
        os.sleep(poll_ms);
        waited += poll_ms;
        match same_known(os, t) {
            None => return Ended::No(UNREAD.to_string()),
            Some(false) => return Ended::Stopped,
            Some(true) => {}
        }
    }
    match os.signal(t.pid, SIGKILL) {
        Sent::Gone => Ended::Stopped,
        Sent::Refused(e) => Ended::No(format!("the system refused the end (error {e})")),
        Sent::Sent => Ended::Forced,
    }
}

/// The holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    Pause,
    Slow,
    Lower,
    Resume,
}

impl Hold {
    pub fn parse(name: &str) -> Option<Hold> {
        match name {
            "pause" => Some(Hold::Pause),
            "slow" => Some(Hold::Slow),
            "lower" => Some(Hold::Lower),
            "resume" => Some(Hold::Resume),
            _ => None,
        }
    }
}

/// How a hold came out: held, or why not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    Held,
    No(String),
}

fn sent_held(s: Sent) -> Result<(), Held> {
    match s {
        Sent::Sent => Ok(()),
        // It exited between the list read and the call: nothing is left to hold, and that is no failure.
        Sent::Gone => Err(Held::No("it is gone".to_string())),
        Sent::Refused(e) => Err(Held::No(format!("the system refused it (error {e})"))),
    }
}

fn hold_process(os: &mut dyn Os, t: &Target, how: Hold) -> Held {
    if !os.alive(t.pid) || !same(os, t) {
        return Held::No(GONE.to_string());
    }
    let run = |os: &mut dyn Os| -> Result<(), Held> {
        match how {
            Hold::Pause => sent_held(os.signal(t.pid, SIGSTOP)),
            Hold::Slow => sent_held(os.priority(t.pid, Priority::Background)),
            Hold::Lower => sent_held(os.priority(t.pid, Priority::Lowest)),
            Hold::Resume => {
                sent_held(os.signal(t.pid, SIGCONT))?;
                if t.was.iter().any(|w| w == "slow") {
                    sent_held(os.priority(t.pid, Priority::Normal))?;
                }
                Ok(())
            }
        }
    };
    run(os).map_or_else(|h| h, |()| Held::Held)
}

/// What the fresh check of a folder says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// The folder may go; `bytes` is what the check counted, when it counted.
    Go { bytes: Option<u64> },
    /// The rule's keep reason.
    Keep(String),
}

/// How a removal came out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removal {
    Removed { bytes: Option<u64> },
    Gone,
    Changed(String),
    Kept(String),
    Failed(String),
}

/// What a plain file showed when it was judged: device, inode, size and both times.
pub fn file_print(m: &std::fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    format!(
        "f:{}:{}:{}:{}.{}:{}.{}",
        m.dev(),
        m.ino(),
        m.size(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec()
    )
}

/// The print the act compares before a removal: a plain file's own, else the folder's.
pub fn judged_print(path: &str) -> Option<String> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Some(file_print(&m)),
        _ => crate::run::folder_print(path),
    }
}

/// True when the folder is on another disk than its parent, or either cannot be read (then it is not removed).
fn is_mount_point(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return true;
    };
    match (path.symlink_metadata(), parent.symlink_metadata()) {
        (Ok(a), Ok(b)) => a.dev() != b.dev(),
        _ => true,
    }
}

fn remove_folder(
    path: &Path,
    judged: Option<&str>,
    check: &mut dyn FnMut() -> Result<Check, ()>,
    remove: &mut dyn FnMut(&Path) -> std::io::Result<()>,
) -> Removal {
    // A name that is not text would be read as another, look-alike folder (its bad bytes become U+FFFD): never act on it.
    let Some(text) = path.to_str() else {
        return Removal::Kept("kept: its name is not plain text, so it was left alone".to_string());
    };
    let before = judged_print(text);
    if judged.is_none() || before.as_deref() != judged {
        // Gone is not a failed removal: nothing is left to remove.
        return if path.symlink_metadata().is_err() {
            Removal::Gone
        } else {
            Removal::Changed("it changed since it was judged, or is gone".to_string())
        };
    }
    // A mount point holds another disk: removing it would walk into that disk.
    if is_mount_point(path) {
        return Removal::Kept("kept: it is a mount point, a folder on another disk".to_string());
    }
    // The reason is plain words: a check that fails keeps the folder.
    let bytes = match check() {
        Ok(Check::Go { bytes }) => bytes,
        Ok(Check::Keep(why)) => return Removal::Kept(why),
        Err(()) => {
            return Removal::Kept(
                "kept: the check could not finish, so it left the folder alone".to_string(),
            )
        }
    };
    // The check reads git and the disk: the folder must still be the one it read.
    if judged_print(text) != before {
        return Removal::Changed("it changed while it was checked".to_string());
    }
    match remove(path) {
        Ok(()) => Removal::Removed { bytes },
        Err(e) => Removal::Failed(e.to_string()),
    }
}

/// Removes the tree at `path`, renewing the lease in `dir` at most once every `every` as the walk enters a subfolder.
fn remove_renewing(dir: &Path, path: &Path, every: Duration) -> std::io::Result<()> {
    let mut last = Instant::now();
    sys::remove_tree_each(path, &mut |_| {
        if last.elapsed() >= every {
            touch_lease(dir);
            last = Instant::now();
        }
    })
}

/// The acts of the Rust engine, in the settings folder `dir`. Each one waits its turn on the lease and runs only
/// while `settings.json` names "rust".
pub struct Acts {
    dir: PathBuf,
    wait: Duration,
}

impl Acts {
    pub fn new(dir: &Path) -> Acts {
        Acts {
            dir: dir.to_path_buf(),
            wait: LEASE_WAIT,
        }
    }

    pub fn waiting(mut self, wait: Duration) -> Acts {
        self.wait = wait;
        self
    }

    fn gated<T>(&self, f: impl FnOnce() -> T) -> Result<T, Refused> {
        with_lease(&self.dir, Some(Engine::Rust), self.wait, f)
    }

    pub fn end(&self, os: &mut dyn Os, t: &Target) -> Result<Ended, Refused> {
        self.gated(|| end_process(os, t, STOP_WAIT_MS, POLL_MS))
    }

    /// Asks the open app `name` to quit, while this engine is the one that acts.
    pub fn quit_app(&self, os: &mut dyn Os, name: &str) -> Result<bool, Refused> {
        self.gated(|| os.quit_app(name))
    }

    pub fn hold(&self, os: &mut dyn Os, t: &Target, how: Hold) -> Result<Held, Refused> {
        self.gated(|| hold_process(os, t, how))
    }

    /// Removes the folder at `path` when it is still the one whose print was `judged` and `check`, asked now, lets it go.
    pub fn remove(
        &self,
        path: &Path,
        judged: Option<&str>,
        check: &mut dyn FnMut() -> Result<Check, ()>,
    ) -> Result<Removal, Refused> {
        // A measuring run asks every check a removal asks, and deletes nothing.
        if crate::engineswitch::acts_off() {
            return Ok(remove_folder(path, judged, check, &mut |_| Ok(())));
        }
        let dir = self.dir.clone();
        self.gated(|| {
            remove_folder(path, judged, check, &mut |p| {
                if p.symlink_metadata()?.is_file() {
                    // Only this user's own file, and only while it is still the one judged.
                    return sys::remove_judged_file(p, sys::effective_uid(), &|m| {
                        Some(file_print(m).as_str()) == judged
                    });
                }
                remove_renewing(&dir, p, RENEW_EVERY)
            })
        })
    }

    /// As `remove`, with the delete itself given (a test's own).
    pub fn remove_with(
        &self,
        path: &Path,
        judged: Option<&str>,
        check: &mut dyn FnMut() -> Result<Check, ()>,
        remove: &mut dyn FnMut(&Path) -> std::io::Result<()>,
    ) -> Result<Removal, Refused> {
        self.gated(|| remove_folder(path, judged, check, remove))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engineswitch::set_engine;

    fn proc(pid: i32, started_ms: i64) -> Process {
        Process {
            pid,
            started_ms,
            ..Default::default()
        }
    }

    /// A fake system: a list that holds `rows` until `gone`, and every call it gets.
    struct Fake {
        rows: Vec<Process>,
        gone: bool,
        gone_on_term: bool,
        unread: bool,
        calls: Vec<String>,
        slept: u64,
    }

    impl Fake {
        fn new(rows: Vec<Process>) -> Fake {
            Fake {
                rows,
                gone: false,
                gone_on_term: false,
                unread: false,
                calls: Vec::new(),
                slept: 0,
            }
        }
    }

    impl Os for Fake {
        fn processes(&mut self) -> Option<Vec<Process>> {
            if self.unread {
                return None;
            }
            Some(if self.gone {
                Vec::new()
            } else {
                self.rows.clone()
            })
        }
        fn signal(&mut self, pid: i32, sig: i32) -> Sent {
            self.calls.push(format!("sig{sig} {pid}"));
            if sig == SIGTERM && self.gone_on_term {
                self.gone = true;
            }
            Sent::Sent
        }
        fn priority(&mut self, pid: i32, how: Priority) -> Sent {
            self.calls.push(format!("{how:?} {pid}"));
            Sent::Sent
        }
        fn alive(&mut self, _pid: i32) -> bool {
            true
        }
        fn sleep(&mut self, ms: u64) {
            self.slept += ms;
        }
    }

    fn scratch(name: &str, engine: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sj-act-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("settings.json"),
            format!(r#"{{"engine":"{engine}"}}"#),
        )
        .unwrap();
        d
    }

    fn target(pid: i32, started_ms: i64, was: &[&str]) -> Target {
        Target {
            pid,
            started_ms,
            was: was.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn remove_tree_leaves_a_mount_inside_and_removes_the_rest() {
        let d = scratch("mount-inside", "rust");
        let top = d.join("judged");
        std::fs::create_dir_all(top.join("a/b")).unwrap();
        std::fs::create_dir_all(top.join("vol")).unwrap();
        std::fs::write(top.join("a/b/f"), "x").unwrap();
        std::fs::write(top.join("vol/keep"), "y").unwrap();
        let mount = top.join("vol");
        let r = sys::remove_tree_with(&top, &|p, _| p == mount);
        assert!(r.is_err());
        assert!(top.join("vol/keep").exists());
        assert!(!top.join("a").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_long_removal_renews_the_lease_file_time() {
        let d = scratch("renew", "rust");
        let top = d.join("judged");
        for i in 0..20 {
            std::fs::create_dir_all(top.join(format!("s{i}/in"))).unwrap();
        }
        let lease = d.join(crate::engineswitch::LEASE_FILE);
        let r = with_lease(&d, Some(Engine::Rust), Duration::from_secs(1), || {
            let old = std::time::SystemTime::now() - Duration::from_secs(200);
            let f = std::fs::OpenOptions::new()
                .write(true)
                .open(&lease)
                .unwrap();
            f.set_modified(old).unwrap();
            drop(f);
            remove_renewing(&d, &top, Duration::ZERO).unwrap();
            std::fs::metadata(&lease).unwrap().modified().unwrap() > old + Duration::from_secs(100)
        })
        .unwrap();
        assert!(r, "the lease file time did not move during the removal");
        assert!(!top.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn remove_tree_removes_a_plain_folder_whole() {
        let d = scratch("plain-tree", "rust");
        let top = d.join("judged");
        std::fs::create_dir_all(top.join("a")).unwrap();
        std::fs::write(top.join("a/f"), "x").unwrap();
        sys::remove_tree(&top).unwrap();
        assert!(!top.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_reused_process_id_is_never_ended() {
        let d = scratch("reuse", "rust");
        let mut os = Fake::new(vec![proc(4242, 2000)]);
        let r = Acts::new(&d).end(&mut os, &target(4242, 1000, &[]));
        assert_eq!(r, Ok(Ended::No(GONE.to_string())));
        assert!(
            os.calls.is_empty(),
            "no signal goes to the new owner of the id"
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_process_that_stops_is_not_force_ended_and_one_that_ignores_the_stop_for_ten_seconds_is() {
        let d = scratch("end", "rust");
        let mut polite = Fake::new(vec![proc(77, 1000)]);
        polite.gone_on_term = true;
        assert_eq!(
            Acts::new(&d).end(&mut polite, &target(77, 1000, &[])),
            Ok(Ended::Stopped)
        );
        assert_eq!(polite.calls, ["sig15 77"]);
        let mut stubborn = Fake::new(vec![proc(77, 1000)]);
        assert_eq!(
            Acts::new(&d).end(&mut stubborn, &target(77, 1000, &[])),
            Ok(Ended::Forced)
        );
        assert_eq!(stubborn.calls, ["sig15 77", "sig9 77"]);
        assert_eq!(stubborn.slept, STOP_WAIT_MS);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_end_with_no_readable_list_is_not_reported_as_stopped() {
        let d = scratch("unread", "rust");
        let mut os = Fake::new(vec![proc(77, 1000)]);
        os.unread = true;
        assert_eq!(
            Acts::new(&d).end(&mut os, &target(77, 1000, &[])),
            Ok(Ended::No(UNREAD.to_string()))
        );
        assert!(os.calls.is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn pause_slow_lower_and_resume_each_make_their_one_call() {
        let d = scratch("hold", "rust");
        let acts = Acts::new(&d);
        for (how, was, want) in [
            (Hold::Pause, &[][..], vec!["sig17 9"]),
            (Hold::Slow, &[][..], vec!["Background 9"]),
            (Hold::Lower, &[][..], vec!["Lowest 9"]),
            (Hold::Resume, &["pause"][..], vec!["sig19 9"]),
            (
                Hold::Resume,
                &["pause", "slow"][..],
                vec!["sig19 9", "Normal 9"],
            ),
        ] {
            let mut os = Fake::new(vec![proc(9, 1)]);
            assert_eq!(
                acts.hold(&mut os, &target(9, 1, was), how),
                Ok(Held::Held),
                "{how:?}"
            );
            assert_eq!(os.calls, want, "{how:?}");
        }
        // A reused id is held by none of them.
        for how in [Hold::Pause, Hold::Slow, Hold::Lower, Hold::Resume] {
            let mut os = Fake::new(vec![proc(9, 2)]);
            assert_eq!(
                acts.hold(&mut os, &target(9, 1, &[]), how),
                Ok(Held::No(GONE.to_string()))
            );
            assert!(os.calls.is_empty());
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_folder_goes_only_while_it_is_the_judged_one_and_the_fresh_check_lets_it_go() {
        let d = scratch("remove", "rust");
        let acts = Acts::new(&d);
        let folder = d.join("work");
        std::fs::create_dir_all(folder.join("sub")).unwrap();
        std::fs::write(folder.join("sub/f"), "x").unwrap();
        let judged = crate::run::folder_print(folder.to_str().unwrap());
        let mut asked = 0;
        // A keep reason keeps it.
        let mut keep = || {
            asked += 1;
            Ok(Check::Keep("kept: unsaved work".to_string()))
        };
        assert_eq!(
            acts.remove(&folder, judged.as_deref(), &mut keep),
            Ok(Removal::Kept("kept: unsaved work".to_string()))
        );
        assert_eq!(asked, 1);
        // A check that cannot finish keeps it.
        let mut broken = || Err(());
        assert!(
            matches!(acts.remove(&folder, judged.as_deref(), &mut broken), Ok(Removal::Kept(w)) if w.contains("could not finish"))
        );
        // A folder that is not the judged one is never asked about.
        let mut never = || panic!("asked");
        assert!(matches!(
            acts.remove(&folder, Some("0:0:0"), &mut never),
            Ok(Removal::Changed(_))
        ));
        assert!(matches!(
            acts.remove(&folder, None, &mut never),
            Ok(Removal::Changed(_))
        ));
        assert!(folder.exists());
        // One that changes while it is checked is kept.
        let f2 = folder.clone();
        let mut changes = move || {
            std::fs::create_dir(f2.join("new")).unwrap();
            Ok(Check::Go { bytes: None })
        };
        assert!(
            matches!(acts.remove(&folder, judged.as_deref(), &mut changes), Ok(Removal::Changed(w)) if w.contains("while it was checked"))
        );
        assert!(folder.exists());
        // The judged folder, the check letting it go: it is removed with what the check counted.
        let judged = crate::run::folder_print(folder.to_str().unwrap());
        let mut go = || Ok(Check::Go { bytes: Some(5) });
        assert_eq!(
            acts.remove(&folder, judged.as_deref(), &mut go),
            Ok(Removal::Removed { bytes: Some(5) })
        );
        assert!(!folder.exists());
        // Gone is no failed removal.
        assert_eq!(
            acts.remove(&folder, judged.as_deref(), &mut go),
            Ok(Removal::Gone)
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn no_act_runs_while_the_setting_is_node_and_each_runs_once_it_is_rust() {
        let d = scratch("gate", "node");
        let acts = Acts::new(&d).waiting(Duration::from_millis(50));
        let folder = d.join("work");
        std::fs::create_dir_all(&folder).unwrap();
        let judged = crate::run::folder_print(folder.to_str().unwrap());
        let refused = Err(Refused::OtherEngine(Engine::Node));
        let mut os = Fake::new(vec![proc(9, 1)]);
        assert_eq!(
            acts.end(&mut os, &target(9, 1, &[])),
            refused.clone().map(|_: ()| Ended::Stopped)
        );
        for how in [Hold::Pause, Hold::Slow, Hold::Lower, Hold::Resume] {
            assert_eq!(
                acts.hold(&mut os, &target(9, 1, &["slow"]), how),
                refused.clone().map(|_: ()| Held::Held),
                "{how:?}"
            );
        }
        let mut go = || Ok(Check::Go { bytes: None });
        assert_eq!(
            acts.remove(&folder, judged.as_deref(), &mut go),
            refused.map(|_: ()| Removal::Gone)
        );
        assert!(
            os.calls.is_empty(),
            "no signal and no priority change: {:?}",
            os.calls
        );
        assert!(folder.exists(), "the folder stays");
        // The switch is read at the moment of the act, not at start.
        assert_eq!(set_engine(&d, Engine::Rust, LEASE_WAIT), Ok(true));
        assert_eq!(
            acts.hold(&mut os, &target(9, 1, &[]), Hold::Pause),
            Ok(Held::Held)
        );
        assert_eq!(set_engine(&d, Engine::Node, LEASE_WAIT), Ok(true));
        assert!(acts
            .hold(&mut os, &target(9, 1, &[]), Hold::Resume)
            .is_err());
        assert_eq!(os.calls, ["sig17 9"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_real_system_pauses_slows_resumes_and_ends_a_child_of_the_test() {
        let d = scratch("real", "rust");
        let acts = Acts::new(&d);
        let mut child = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        let started = {
            let mut os = RealOs;
            os.processes()
                .and_then(|l| l.into_iter().find(|p| p.pid == pid))
                .map(|p| p.started_ms)
        };
        let Some(started_ms) = started else {
            // No process list on this system (Linux): nothing to judge a start time by.
            child.kill().unwrap();
            child.wait().unwrap();
            std::fs::remove_dir_all(&d).unwrap();
            return;
        };
        // The test is the child's parent: it reaps the child as the stop arrives, so the process leaves the list.
        let reaper = std::thread::spawn(move || child.wait().unwrap());
        let t = target(pid, started_ms, &["slow"]);
        let mut os = RealOs;
        assert_eq!(acts.hold(&mut os, &t, Hold::Pause), Ok(Held::Held));
        assert_eq!(acts.hold(&mut os, &t, Hold::Resume), Ok(Held::Held));
        // A start time that is not the child's is never signalled.
        assert_eq!(
            acts.end(&mut os, &target(pid, started_ms + 10_000, &[])),
            Ok(Ended::No(GONE.to_string()))
        );
        assert_eq!(acts.end(&mut os, &t), Ok(Ended::Stopped));
        let status = reaper.join().unwrap();
        assert!(!status.success());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
