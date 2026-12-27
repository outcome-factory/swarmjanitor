//! The planted leftovers, on the Rust judge: a real process that is finished (its parent is gone) and a real process
//! that is live (its parent, this test, runs), planted as `test/_lib/plant.mjs` plants them for the Node engine. The
//! process list is read with `ps` here, in the test only; the engine itself never starts `ps`. The finished one is
//! judged for removal, each live one is kept. Nothing is ended by the judge: the test ends what it planted.

use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use swarmjanitor::rulejudge::{judge_process, not_ported, rules, Look};
use swarmjanitor::shapes::{find, FindCtx, PORTED};
use swarmjanitor::types::{Process, Verdict};

const FINISHED: &str = "node --test planted-finished.test.mjs";
const LIVE: &str = "node --test planted-kept.test.mjs";

fn list() -> Vec<Process> {
    let out = Command::new("ps")
        .args(["-axo", "pid=,ppid=,uid=,stat=,args="])
        .output()
        .expect("ps runs in the test");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        // The shell that starts an orphan names the orphan's command too, until it ends: it is no planted process.
        .filter(|l| !l.contains("exec -a"))
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (pid, ppid, uid, stat) = (it.next()?, it.next()?, it.next()?, it.next()?);
            Some(Process {
                pid: pid.parse().ok()?,
                ppid: ppid.parse().ok()?,
                uid: uid.parse().ok()?,
                started_ms: 0,
                stopped: stat.starts_with('T'),
                command: it.collect::<Vec<_>>().join(" "),
                ..Process::default()
            })
        })
        .collect()
}

fn orphan(argv0: &str) -> i32 {
    let out = Command::new("/bin/bash")
        .args([
            "-c",
            "exec -a \"$1\" sleep 600 </dev/null >/dev/null 2>&1 & echo $!",
            "_",
            argv0,
        ])
        .output()
        .expect("bash runs");
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

fn owned(argv0: &str) -> Child {
    Command::new("sleep")
        .arg0(argv0)
        .arg("600")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .expect("sleep runs")
}

fn end(pid: i32) {
    let _ = Command::new("kill").arg(pid.to_string()).status();
}

/// Plants one finished and one live process whose command line is given, judges both by `rule`, and ends them.
/// Returns the verdicts of (finished, live); a verdict is `None` when the rule did not find the process.
fn pair(
    rule: &str,
    finished_cmd: &str,
    live_cmd: &str,
    ctx: &FindCtx,
) -> (Option<Verdict>, Option<Verdict>) {
    let finished = orphan(finished_cmd);
    let mut live = owned(live_cmd);
    std::thread::sleep(Duration::from_millis(300));
    let procs: Vec<Process> = list()
        .into_iter()
        .map(|mut p| {
            p.started_ms = -3_600_000; // started an hour before `now_ms`, past every grace
            p
        })
        .collect();
    let me = procs
        .iter()
        .find(|p| p.pid == live.id() as i32)
        .unwrap()
        .uid;
    let look = Look {
        procs: Some(procs.clone()),
        sessions_readable: true,
        user_id: Some(me),
        now_ms: 0,
        home: "/Users/test".into(),
        ..Look::default()
    };
    let found = find(rule, &procs, ctx);
    let got = |pid: i32| {
        let p = found.iter().find(|p| p.pid == pid).cloned();
        p.map(|p| judge_process(rule, &p, &look))
    };
    let out = (got(finished), got(live.id() as i32));
    // What the test planted, ended before any assert can leave it running.
    end(finished);
    let _ = live.kill();
    let _ = live.wait();
    out
}

/// The finished one is judged for removal; the live one, a child of this test whose parent runs, is kept or not found.
fn assert_pair(rule: &str, finished_cmd: &str, live_cmd: &str, ctx: &FindCtx) {
    let (fin, live) = pair(rule, finished_cmd, live_cmd, ctx);
    assert!(
        matches!(fin, Some(Verdict::Remove(_))),
        "{rule}: the finished one is judged for removal: {fin:?}"
    );
    assert!(
        live.as_ref().is_none_or(Verdict::is_keep),
        "{rule}: the live one is kept: {live:?}"
    );
    // The line the full run on a Mac prints for each rule that passes; a rule that fails prints none.
    println!("planted-pass {rule}");
}

#[test]
fn the_planted_finished_test_run_goes_and_the_live_one_is_kept() {
    assert_pair("orphan-test-run", FINISHED, LIVE, &FindCtx::default());
}

#[test]
fn the_planted_finished_tool_server_goes_and_the_live_one_is_kept() {
    let cmd = "npx -y @planted/files-server";
    assert_pair("unconnected-tool-server", cmd, cmd, &FindCtx::default());
}

#[test]
fn the_planted_finished_session_leftover_goes_and_the_live_one_is_kept() {
    let shell = |n: u8| {
        format!("/bin/zsh -c source /tmp/planted/.claude/shell-snapshots/snapshot-zsh-{n}.sh && eval 'npm run watch'")
    };
    assert_pair(
        "gone-session-leftover",
        &shell(1),
        &shell(2),
        &FindCtx::default(),
    );
}

#[test]
fn the_planted_finished_headless_browser_goes_and_the_live_one_is_kept() {
    let root = "/tmp/planted-browser".to_string();
    let browser = |profile: &str| {
        format!("{root}/Chromium.app/Contents/MacOS/chrome-headless-shell --headless=new --user-data-dir={root}/{profile}")
    };
    let ctx = FindCtx {
        temp_roots: vec![root.clone()],
        ..FindCtx::default()
    };
    assert_pair(
        "orphan-headless-browser",
        &browser("finished-profile"),
        &browser("kept-profile"),
        &ctx,
    );
}

// ── scenes: a finished and a live process planted together, with the look a rule reads beside them ──────────────────

use std::collections::{HashMap, HashSet};
use swarmjanitor::owners::board::Board;

/// How a planted process comes to be: with no parent, with this test as its parent, or in a group of its own.
#[derive(Clone, Copy)]
enum Kind {
    Orphan,
    Owned,
    Alone,
}

/// What a scene plants: a process named `cmd`, stopped when `stopped`.
struct Plant<'a> {
    kind: Kind,
    cmd: &'a str,
    stopped: bool,
}

/// Ends every process a scene planted, on drop, so a failed assert leaves nothing running.
struct Guard {
    pids: Vec<i32>,
    children: Vec<Child>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        for pid in &self.pids {
            let _ = Command::new("kill")
                .args(["-CONT", &pid.to_string()])
                .status();
            end(*pid);
        }
        for c in &mut self.children {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// A finished and a live process, the process list read with `ps`, and the user they run as.
struct Scene {
    fin: i32,
    live: i32,
    procs: Vec<Process>,
    me: u32,
    _guard: Guard,
}

fn put(p: &Plant, guard: &mut Guard) -> i32 {
    let pid = match p.kind {
        Kind::Orphan => orphan(p.cmd),
        Kind::Owned | Kind::Alone => {
            let mut c = Command::new("sleep");
            c.arg0(p.cmd)
                .arg("600")
                .stdin(Stdio::null())
                .stdout(Stdio::null());
            if matches!(p.kind, Kind::Alone) {
                c.process_group(0);
            }
            let child = c.spawn().expect("sleep runs");
            let pid = child.id() as i32;
            guard.children.push(child);
            pid
        }
    };
    guard.pids.push(pid);
    if p.stopped {
        let _ = Command::new("kill")
            .args(["-STOP", &pid.to_string()])
            .status();
    }
    pid
}

fn scene(finished: Plant, live: Plant) -> Scene {
    let mut guard = Guard {
        pids: Vec::new(),
        children: Vec::new(),
    };
    let fin = put(&finished, &mut guard);
    let live = put(&live, &mut guard);
    std::thread::sleep(Duration::from_millis(300));
    let procs: Vec<Process> = list()
        .into_iter()
        .map(|mut p| {
            p.started_ms = -3_600_000; // started an hour before `now_ms`, past every grace
            p
        })
        .collect();
    let me = procs
        .iter()
        .find(|p| p.pid == live)
        .expect("the live one runs")
        .uid;
    Scene {
        fin,
        live,
        procs,
        me,
        _guard: guard,
    }
}

fn base_look(s: &Scene) -> Look {
    Look {
        procs: Some(s.procs.clone()),
        sessions_readable: true,
        user_id: Some(s.me),
        now_ms: 0,
        home: "/Users/test".into(),
        ..Look::default()
    }
}

/// Judges what `found` holds of the scene by `rule`: the finished one for removal, the live one kept or not found.
fn assert_scene(rule: &str, s: &Scene, found: &[Process], look: &Look) {
    let got = |pid: i32| {
        found
            .iter()
            .find(|p| p.pid == pid)
            .map(|p| judge_process(rule, p, look))
    };
    let (fin, live) = (got(s.fin), got(s.live));
    assert!(
        matches!(fin, Some(Verdict::Remove(_))),
        "{rule}: the finished one is judged for removal: {fin:?}"
    );
    assert!(
        live.as_ref().is_none_or(Verdict::is_keep),
        "{rule}: the live one is kept: {live:?}"
    );
    println!("planted-pass {rule}");
}

/// The marks of one rule's bulk runs; the rule's name is in them, so tests that run side by side never see each other.
fn bulk_marks(rule: &str) -> swarmjanitor::bulk::Marks {
    swarmjanitor::bulk::Marks {
        bulk: format!("^planted-bulk-{rule}-"),
        never_touch: format!("^planted-bulk-{rule}-keep"),
        lower_only: None,
        lower_only_under: String::new(),
        pause_foreground: true,
    }
}

/// A bulk run is acted on while the Mac has the heat the rule wants; one that holds a never-touch process is left be.
fn bulk_pair(rule: &str, heat: (bool, bool), stopped: bool) {
    let (done, keep) = (
        format!("planted-bulk-{rule}-finished"),
        format!("planted-bulk-{rule}-keep"),
    );
    let alone = |cmd: &str| Plant {
        kind: Kind::Alone,
        cmd: Box::leak(cmd.to_string().into_boxed_str()),
        stopped,
    };
    let s = scene(alone(&done), alone(&keep));
    let look = Look {
        bulk_marks: Some(bulk_marks(rule)),
        heat: Some(heat),
        listening: Some(HashSet::new()),
        ..base_look(&s)
    };
    let found = swarmjanitor::bulk::find(rule, &s.procs, &bulk_marks(rule), &look);
    assert_scene(rule, &s, &found, &look);
}

#[test]
fn the_planted_finished_bulk_run_is_lowered_and_the_one_with_a_never_touch_process_is_kept() {
    bulk_pair("lower-bulk-work", (false, true), false);
}

#[test]
fn the_planted_finished_bulk_run_is_paused_and_the_one_with_a_never_touch_process_runs_on() {
    bulk_pair("pause-bulk-work", (false, true), false);
}

#[test]
fn the_planted_paused_bulk_run_is_resumed_and_the_one_with_a_never_touch_process_stays_paused() {
    bulk_pair("resume-bulk-work", (false, false), true);
}

#[test]
fn the_planted_quiet_dev_server_goes_and_the_one_with_a_client_is_kept() {
    let orph = |cmd| Plant {
        kind: Kind::Orphan,
        cmd,
        stopped: false,
    };
    let s = scene(
        orph("node planted-web/server.js dev"),
        orph("node planted-api/server.js dev"),
    );
    let mut look = base_look(&s);
    look.tcp = HashMap::from([(s.fin, (true, false)), (s.live, (true, true))]);
    look.quiet_ms = HashMap::from([(s.fin, 7_200_000), (s.live, 7_200_000)]);
    let found = find("idle-dev-server", &s.procs, &FindCtx::default());
    assert_scene("idle-dev-server", &s, &found, &look);
}

#[test]
fn the_planted_idle_simulator_goes_and_the_one_a_session_just_used_is_kept() {
    let (a, b) = (
        "0A0A0A0A-1111-2222-3333-444444444444",
        "0B0B0B0B-1111-2222-3333-444444444444",
    );
    let sim = |d: &str| {
        format!("launchd_sim /tmp/planted/CoreSimulator/Devices/{d}/data/var/run/launchd_bootstrap.plist")
    };
    let (sa, sb) = (sim(a), sim(b));
    let user = format!("xcrun simctl install {b} Planted.app");
    let user = Plant {
        kind: Kind::Owned,
        cmd: &user,
        stopped: false,
    };
    let mut guard_scene = scene(
        Plant {
            kind: Kind::Orphan,
            cmd: &sa,
            stopped: false,
        },
        Plant {
            kind: Kind::Orphan,
            cmd: &sb,
            stopped: false,
        },
    );
    // A session that named device B: planted beside the pair, ended with it, and read in the same process list.
    let extra = put(&user, &mut guard_scene._guard);
    std::thread::sleep(Duration::from_millis(300));
    guard_scene.procs = list()
        .into_iter()
        .map(|mut p| {
            p.started_ms = -3_600_000;
            p
        })
        .collect();
    assert!(guard_scene.procs.iter().any(|p| p.pid == extra));
    let mut look = base_look(&guard_scene);
    look.quiet_ms = HashMap::from([(guard_scene.fin, 3_600_000), (guard_scene.live, 3_600_000)]);
    let found = find("idle-simulator", &guard_scene.procs, &FindCtx::default());
    assert_scene("idle-simulator", &guard_scene, &found, &look);
}

fn boards(root: &str) -> Vec<Board> {
    for run in ["run-done", "run-live"] {
        std::fs::create_dir_all(format!("{root}/worktrees/{run}")).unwrap();
    }
    vec![Board {
        worktrees: format!("{root}/worktrees"),
        work: None,
        runs: vec![
            ("run-done".into(), "done".into()),
            ("run-live".into(), "running".into()),
        ],
        tickets: Vec::new(),
    }]
}

#[test]
fn the_planted_app_of_a_finished_board_run_goes_and_the_one_of_a_live_run_is_kept() {
    let root = std::env::temp_dir().join(format!("sj-planted-app-{}", std::process::id()));
    let root = root.to_string_lossy().to_string();
    let app =
        |run: &str| format!("{root}/worktrees/{run}/.proof/Proof.app/Contents/MacOS/Proof --serve");
    let (done, live) = (app("run-done"), app("run-live"));
    let orph = |cmd: &str| Plant {
        kind: Kind::Orphan,
        cmd: Box::leak(cmd.to_string().into_boxed_str()),
        stopped: false,
    };
    let b = boards(&root);
    let s = scene(orph(&done), orph(&live));
    let ctx = FindCtx {
        boards: b.clone(),
        ..FindCtx::default()
    };
    let mut look = base_look(&s);
    look.boards = b;
    let found = find("gone-job-app", &s.procs, &ctx);
    let _ = std::fs::remove_dir_all(&root);
    assert_scene("gone-job-app", &s, &found, &look);
}

#[test]
fn the_planted_quiet_headless_job_of_a_finished_run_goes_and_the_one_of_a_live_run_is_kept() {
    use swarmjanitor::rulejudge::HeadlessJob;
    let root = std::env::temp_dir().join(format!("sj-planted-job-{}", std::process::id()));
    let root = root.to_string_lossy().to_string();
    let b = boards(&root);
    let orph = Plant {
        kind: Kind::Orphan,
        cmd: "agent-job -p planted",
        stopped: false,
    };
    let s = scene(
        Plant {
            kind: orph.kind,
            cmd: orph.cmd,
            stopped: false,
        },
        Plant {
            kind: orph.kind,
            cmd: orph.cmd,
            stopped: false,
        },
    );
    let job = |run: &str| HeadlessJob {
        cwd: Some(format!("{root}/worktrees/{run}")),
        quiet_ms: 3_600_000,
    };
    let mut look = base_look(&s);
    look.boards = b;
    look.headless = HashMap::from([(s.fin, job("run-done")), (s.live, job("run-live"))]);
    let ctx = FindCtx {
        headless_pids: vec![s.fin, s.live],
        ..FindCtx::default()
    };
    let found = find("quiet-headless-job", &s.procs, &ctx);
    let _ = std::fs::remove_dir_all(&root);
    assert_scene("quiet-headless-job", &s, &found, &look);
}

/// The ported rules that have a planted pair here. A rule ported later without a pair fails the next test.
const PLANTED_PROCESS: [&str; 11] = [
    "lower-bulk-work",
    "pause-bulk-work",
    "resume-bulk-work",
    "idle-dev-server",
    "idle-simulator",
    "gone-job-app",
    "quiet-headless-job",
    "orphan-test-run",
    "unconnected-tool-server",
    "gone-session-leftover",
    "orphan-headless-browser",
];
const PLANTED_FOLDER: [&str; 1] = ["dev-caches"];
/// Ported rules with no pair yet: each needs state beyond a process or a folder (board runs, session marks, bulk
/// lists, ports, device use, git, heat). The list only shrinks: a name that has a pair is refused here.
const NOT_YET_PLANTED: [&str; 18] = [
    "dead-test-runs",
    "idle-tool-servers",
    "idle-node-modules",
    "rebuildable-folders",
    "session-scratch",
    "worktrees",
    "plain-copies",
    "temp-entries",
    "private-tmp-folders",
    "listed-run-folders",
    "finished-board-runs",
    "module-caches",
    "claude-vm-images",
    "uv-cache-entries",
    "chrome-copies",
    "test-folders",
    "closed-ticket-folders",
    "playwright-browsers",
];

#[test]
fn every_ported_rule_has_a_planted_pair_or_is_named_as_not_yet_planted() {
    let mut ported: Vec<&str> = PORTED.to_vec();
    ported.extend(swarmjanitor::foldrules::FOLDER_PORTED);
    let mut planted: Vec<&str> = PLANTED_PROCESS.to_vec();
    planted.extend(PLANTED_FOLDER);
    for r in &ported {
        let (p, n) = (planted.contains(r), NOT_YET_PLANTED.contains(r));
        assert!(
            p || n,
            "ported rule {r} has no planted pair and is not named as not yet planted"
        );
        assert!(
            !(p && n),
            "rule {r} has a planted pair: take it off the not-yet list"
        );
    }
    for r in planted.iter().chain(NOT_YET_PLANTED.iter()) {
        assert!(ported.contains(r), "{r} is not a ported rule");
    }
}

#[test]
fn the_planted_finished_test_run_goes_and_the_live_one_is_kept() {
    assert_pair("orphan-test-run", FINISHED, LIVE, &FindCtx::default());
}

#[test]
fn the_planted_finished_tool_server_goes_and_the_live_one_is_kept() {
    let cmd = "npx -y @planted/files-server";
    assert_pair("unconnected-tool-server", cmd, cmd, &FindCtx::default());
}

#[test]
fn the_planted_finished_session_leftover_goes_and_the_live_one_is_kept() {
    let shell = |n: u8| {
        format!("/bin/zsh -c source /tmp/planted/.claude/shell-snapshots/snapshot-zsh-{n}.sh && eval 'npm run watch'")
    };
    assert_pair(
        "gone-session-leftover",
        &shell(1),
        &shell(2),
        &FindCtx::default(),
    );
}

#[test]
fn the_planted_finished_headless_browser_goes_and_the_live_one_is_kept() {
    let root = "/tmp/planted-browser".to_string();
    let browser = |profile: &str| {
        format!("{root}/Chromium.app/Contents/MacOS/chrome-headless-shell --headless=new --user-data-dir={root}/{profile}")
    };
    let ctx = FindCtx {
        temp_roots: vec![root.clone()],
        ..FindCtx::default()
    };
    assert_pair(
        "orphan-headless-browser",
        &browser("finished-profile"),
        &browser("kept-profile"),
        &ctx,
    );
}

/// The ported rules that have a planted pair here. A rule ported later without a pair fails the next test.
const PLANTED_PROCESS: [&str; 4] = [
    "orphan-test-run",
    "unconnected-tool-server",
    "gone-session-leftover",
    "orphan-headless-browser",
];
const PLANTED_FOLDER: [&str; 1] = ["dev-caches"];
/// Ported rules with no pair yet: each needs state beyond a process or a folder (board runs, session marks, bulk
/// lists, ports, device use, git, heat). The list only shrinks: a name that has a pair is refused here.
const NOT_YET_PLANTED: [&str; 25] = [
    "lower-bulk-work",
    "pause-bulk-work",
    "resume-bulk-work",
    "dead-test-runs",
    "idle-tool-servers",
    "gone-job-app",
    "idle-simulator",
    "idle-dev-server",
    "quiet-headless-job",
    "idle-node-modules",
    "rebuildable-folders",
    "session-scratch",
    "worktrees",
    "plain-copies",
    "temp-entries",
    "private-tmp-folders",
    "listed-run-folders",
    "finished-board-runs",
    "module-caches",
    "claude-vm-images",
    "uv-cache-entries",
    "chrome-copies",
    "test-folders",
    "closed-ticket-folders",
    "playwright-browsers",
];

#[test]
fn every_ported_rule_has_a_planted_pair_or_is_named_as_not_yet_planted() {
    let mut ported: Vec<&str> = PORTED.to_vec();
    ported.extend(swarmjanitor::foldrules::FOLDER_PORTED);
    let mut planted: Vec<&str> = PLANTED_PROCESS.to_vec();
    planted.extend(PLANTED_FOLDER);
    for r in &ported {
        let (p, n) = (planted.contains(r), NOT_YET_PLANTED.contains(r));
        assert!(
            p || n,
            "ported rule {r} has no planted pair and is not named as not yet planted"
        );
        assert!(
            !(p && n),
            "rule {r} has a planted pair: take it off the not-yet list"
        );
    }
    for r in planted.iter().chain(NOT_YET_PLANTED.iter()) {
        assert!(ported.contains(r), "{r} is not a ported rule");
    }
}

#[test]
fn every_rule_is_judged_by_a_ported_pair_or_named_as_not_ported_and_kept() {
    let ported = rules().iter().filter(|r| PORTED.contains(&r.name.as_str()));
    assert_eq!(ported.count(), PORTED.len());
    assert_eq!(
        not_ported().len() + PORTED.len() + swarmjanitor::foldrules::FOLDER_PORTED.len(),
        rules().len()
    );
}

#[test]
fn the_planted_finished_dev_cache_goes_and_the_one_a_process_holds_open_is_kept() {
    use swarmjanitor::foldrules::{find_dev_caches, judge_dev_cache};
    let root = std::env::temp_dir().join(format!("sj-planted-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (done, live) = (root.join("done"), root.join("live"));
    for d in [&done, &live] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::write(d.join("f"), vec![b'x'; 1_500_000]).unwrap();
    }
    let uid = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&root).unwrap());
    let look = swarmjanitor::judge::Look {
        read: true,
        user_id: uid,
        cwds: Some(Vec::new()),
        open_paths: Some(vec![live.join("f").to_string_lossy().to_string()]),
        procs: Some(Vec::new()),
        low_space: true,
        ..Default::default()
    };
    let dirs = vec![
        done.to_string_lossy().to_string(),
        live.to_string_lossy().to_string(),
    ];
    let found = find_dev_caches(&dirs, None, None, uid);
    let verdicts: Vec<_> = found.iter().map(|c| judge_dev_cache(c, &look)).collect();
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        matches!(verdicts[0], Verdict::Remove(_)),
        "{:?}",
        verdicts[0]
    );
    assert!(verdicts[1].is_keep(), "{:?}", verdicts[1]);
}
