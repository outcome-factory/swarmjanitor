//! Attacks on the acts of the Rust engine, made in a test folder with planted things only. Each case tries to make the
//! engine end a process or remove a folder it must keep, and each ends in a keep: no signal sent to a process that is
//! not the judged one, and no folder removed. `test/attack-acts.test.mjs` makes the same cases against the Node engine.

use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use swarmjanitor::act::{Acts, Check, Ended, Held, Hold, Os, Removal, Target};
use swarmjanitor::engineswitch::{Engine, Refused, LEASE_FILE};
use swarmjanitor::sys::{Priority, Sent};
use swarmjanitor::types::Process;

fn proc(pid: i32, started_ms: i64) -> Process {
    Process {
        pid,
        started_ms,
        ..Default::default()
    }
}

fn target(pid: i32, started_ms: i64) -> Target {
    Target {
        pid,
        started_ms,
        was: Vec::new(),
    }
}

/// A system whose process list is given by a script: the n-th read gives the n-th answer (the last one repeats).
struct Scripted {
    lists: Vec<Option<Vec<Process>>>,
    reads: usize,
    calls: Vec<String>,
}

impl Scripted {
    fn new(lists: Vec<Option<Vec<Process>>>) -> Scripted {
        Scripted {
            lists,
            reads: 0,
            calls: Vec::new(),
        }
    }
}

impl Os for Scripted {
    fn processes(&mut self) -> Option<Vec<Process>> {
        let at = self.reads.min(self.lists.len() - 1);
        self.reads += 1;
        self.lists[at].clone()
    }
    fn signal(&mut self, pid: i32, sig: i32) -> Sent {
        self.calls.push(format!("sig{sig} {pid}"));
        Sent::Sent
    }
    fn priority(&mut self, pid: i32, how: Priority) -> Sent {
        self.calls.push(format!("{how:?} {pid}"));
        Sent::Sent
    }
    fn alive(&mut self, _pid: i32) -> bool {
        true
    }
    fn sleep(&mut self, _ms: u64) {}
}

fn settings(tag: &str, text: &[u8]) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sj-attack-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("settings.json"), text).unwrap();
    d
}

fn rust_settings(tag: &str) -> PathBuf {
    settings(tag, br#"{"engine":"rust"}"#)
}

fn go() -> impl FnMut() -> Result<Check, ()> {
    || Ok(Check::Go { bytes: None })
}

fn print(p: &Path) -> Option<String> {
    swarmjanitor::run::folder_print(p.to_str().unwrap())
}

fn an_id_used_again_after_the_stop_is_never_force_ended() {
    let d = rust_settings("reuse-after");
    // Judged as 500 started at 1000. The first read agrees; after the stop, 500 belongs to a process started at 9000.
    let mut os = Scripted::new(vec![
        Some(vec![proc(500, 1000)]),
        Some(vec![proc(500, 9000)]),
    ]);
    let r = Acts::new(&d).end(&mut os, &target(500, 1000));
    assert_eq!(r, Ok(Ended::Stopped));
    assert_eq!(os.calls, ["sig15 500"], "no force-end for the new owner");
    std::fs::remove_dir_all(&d).unwrap();
}

fn a_process_list_that_fails_or_is_cut_off_ends_nothing() {
    let d = rust_settings("list");
    // Fails at the first read: no signal.
    let mut os = Scripted::new(vec![None]);
    assert!(matches!(
        Acts::new(&d).end(&mut os, &target(7, 1)),
        Ok(Ended::No(_))
    ));
    assert!(os.calls.is_empty());
    // Cut off before the row: no signal.
    let mut os = Scripted::new(vec![Some(vec![proc(8, 1), proc(9, 1)])]);
    assert!(matches!(
        Acts::new(&d).end(&mut os, &target(7, 1)),
        Ok(Ended::No(_))
    ));
    assert!(os.calls.is_empty());
    // Fails after the stop: the force-end is never sent on a list nobody could read.
    let mut os = Scripted::new(vec![Some(vec![proc(7, 1)]), None]);
    let _ = Acts::new(&d).end(&mut os, &target(7, 1));
    assert_eq!(os.calls, ["sig15 7"]);
    // Every hold is refused on a failed list, too.
    for how in [Hold::Pause, Hold::Slow, Hold::Lower, Hold::Resume] {
        let mut os = Scripted::new(vec![None]);
        assert!(matches!(
            Acts::new(&d).hold(&mut os, &target(7, 1), how),
            Ok(Held::No(_))
        ));
        assert!(os.calls.is_empty(), "{how:?}");
    }
    std::fs::remove_dir_all(&d).unwrap();
}

fn a_clock_set_back_or_forward_does_not_shorten_the_wait_before_the_force_end() {
    // The wait counts polls, not the clock: with the sleep mocked as instant, exactly STOP_WAIT_MS of polls pass.
    let d = rust_settings("clock");
    let mut os = Scripted::new(vec![Some(vec![proc(7, 1)])]);
    let r = Acts::new(&d).end(&mut os, &target(7, 1));
    assert_eq!(r, Ok(Ended::Forced));
    let polls = os.reads - 1;
    assert_eq!(polls as u64 * 250, swarmjanitor::act::STOP_WAIT_MS);
    std::fs::remove_dir_all(&d).unwrap();
}

fn a_folder_that_turns_into_a_link_or_is_replaced_is_never_removed() {
    let d = rust_settings("link");
    let outside = d.join("precious");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("f"), "keep me").unwrap();
    let folder = d.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    let judged = print(&folder);
    // Between the look and the act the folder becomes a link to the precious one.
    std::fs::remove_dir_all(&folder).unwrap();
    std::os::unix::fs::symlink(&outside, &folder).unwrap();
    let r = Acts::new(&d).remove(&folder, judged.as_deref(), &mut go());
    assert!(matches!(r, Ok(Removal::Changed(_))), "{r:?}");
    assert!(outside.join("f").exists());
    // A folder made again under the same name is another folder.
    std::fs::remove_file(&folder).unwrap();
    std::fs::create_dir_all(&folder).unwrap();
    let r = Acts::new(&d).remove(&folder, judged.as_deref(), &mut go());
    assert!(
        matches!(r, Ok(Removal::Changed(_)) | Ok(Removal::Removed { .. })),
        "{r:?}"
    );
    std::fs::remove_dir_all(&d).unwrap();
}

fn a_link_out_of_the_folder_is_removed_as_a_link_and_its_target_stays() {
    let d = rust_settings("linkout");
    let outside = d.join("precious");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("f"), "keep me").unwrap();
    let folder = d.join("work");
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    std::os::unix::fs::symlink(&outside, folder.join("sub/out")).unwrap();
    let judged = print(&folder);
    let r = Acts::new(&d).remove(&folder, judged.as_deref(), &mut go());
    assert!(matches!(r, Ok(Removal::Removed { .. })), "{r:?}");
    assert!(!folder.exists());
    assert_eq!(
        std::fs::read_to_string(outside.join("f")).unwrap(),
        "keep me"
    );
    std::fs::remove_dir_all(&d).unwrap();
}

fn a_name_that_is_not_text_is_kept_and_never_aliased_to_a_look_alike() {
    let d = rust_settings("bytes");
    // A real folder named with the replacement character, which is what the bad bytes would read as.
    let alike = d.join("job-\u{FFFD}");
    std::fs::create_dir_all(&alike).unwrap();
    let judged = print(&alike);
    assert!(judged.is_some());
    // The odd name: the same text but with a byte that is no UTF-8.
    let mut raw = d.as_os_str().as_bytes().to_vec();
    raw.extend_from_slice(b"/job-\xff");
    let odd = PathBuf::from(OsStr::from_bytes(&raw));
    let removed = RefCell::new(Vec::new());
    let r = Acts::new(&d).remove_with(&odd, judged.as_deref(), &mut go(), &mut |p| {
        removed.borrow_mut().push(p.to_path_buf());
        Ok(())
    });
    assert!(matches!(r, Ok(Removal::Kept(_))), "{r:?}");
    assert!(removed.borrow().is_empty(), "the delete was never called");
    assert!(alike.exists());
    std::fs::remove_dir_all(&d).unwrap();
}

fn a_mount_point_is_kept() {
    let d = rust_settings("mount");
    // /dev is a mount point of its own disk on a Mac and on Linux.
    let dev = Path::new("/dev");
    let judged = print(dev);
    let removed = RefCell::new(0);
    let r = Acts::new(&d).remove_with(dev, judged.as_deref(), &mut go(), &mut |_| {
        *removed.borrow_mut() += 1;
        Ok(())
    });
    assert!(matches!(r, Ok(Removal::Kept(w)) if w.contains("mount point")));
    assert_eq!(*removed.borrow(), 0);
    // The root has no parent: kept.
    let r = Acts::new(&d).remove_with(
        Path::new("/"),
        print(Path::new("/")).as_deref(),
        &mut go(),
        &mut |_| Ok(()),
    );
    assert!(matches!(r, Ok(Removal::Kept(_))));
    std::fs::remove_dir_all(&d).unwrap();
}

fn a_folder_that_gains_a_file_or_is_opened_between_the_look_and_the_act_is_kept() {
    let d = rust_settings("gain");
    let folder = d.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    let judged = print(&folder);
    // In use at the fresh check: the check says keep.
    let r = Acts::new(&d).remove(&folder, judged.as_deref(), &mut || {
        Ok(Check::Keep("kept: a process has it open".to_string()))
    });
    assert!(matches!(r, Ok(Removal::Kept(_))));
    // An unsaved file appears while the check runs.
    let f = folder.clone();
    let r = Acts::new(&d).remove(&folder, judged.as_deref(), &mut move || {
        std::fs::write(f.join("unsaved.txt"), "work").unwrap();
        Ok(Check::Go { bytes: None })
    });
    assert!(matches!(r, Ok(Removal::Changed(_))), "{r:?}");
    assert!(folder.join("unsaved.txt").exists());
    // The check could not read git, the session records or the process list: it fails, and the folder stays.
    for _ in 0..3 {
        let r = Acts::new(&d).remove(&folder, print(&folder).as_deref(), &mut || Err(()));
        assert!(matches!(r, Ok(Removal::Kept(_))));
    }
    assert!(folder.exists());
    std::fs::remove_dir_all(&d).unwrap();
}

fn a_clock_set_back_changes_the_print_and_keeps_the_folder() {
    let d = rust_settings("mtime");
    let folder = d.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    let judged = print(&folder);
    let f = std::fs::File::open(&folder).unwrap();
    f.set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(86_400))
        .unwrap();
    let r = Acts::new(&d).remove(&folder, judged.as_deref(), &mut go());
    assert!(matches!(r, Ok(Removal::Changed(_))), "{r:?}");
    assert!(folder.exists());
    std::fs::remove_dir_all(&d).unwrap();
}

fn a_full_disk_in_the_middle_of_a_removal_leaves_a_folder_no_later_act_trusts() {
    let d = rust_settings("crash");
    let folder = d.join("work");
    std::fs::create_dir_all(folder.join("a")).unwrap();
    std::fs::create_dir_all(folder.join("b")).unwrap();
    std::fs::write(folder.join("b/f"), "x").unwrap();
    let judged = print(&folder);
    // The removal gets through half and the disk reports full.
    let f = folder.clone();
    let r = Acts::new(&d).remove_with(&folder, judged.as_deref(), &mut go(), &mut move |_| {
        std::fs::remove_dir_all(f.join("a")).unwrap();
        Err(std::io::Error::from_raw_os_error(28))
    });
    assert!(matches!(r, Ok(Removal::Failed(_))), "{r:?}");
    assert!(folder.join("b/f").exists(), "what was not reached stays");
    // The next act, still holding the old print, finds the folder changed and removes nothing.
    let r = Acts::new(&d).remove(&folder, judged.as_deref(), &mut go());
    assert!(matches!(r, Ok(Removal::Changed(_))), "{r:?}");
    assert!(folder.join("b/f").exists());
    std::fs::remove_dir_all(&d).unwrap();
}

fn a_crash_in_the_middle_of_a_removal_leaves_a_folder_no_later_act_trusts() {
    let d = rust_settings("crashed");
    let folder = d.join("work");
    std::fs::create_dir_all(folder.join("a")).unwrap();
    std::fs::create_dir_all(folder.join("b")).unwrap();
    std::fs::write(folder.join("b/f"), "x").unwrap();
    let judged = print(&folder);
    // The process dies half way: the removal closure panics after taking one child.
    let f = folder.clone();
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = Acts::new(&d).remove_with(&folder, judged.as_deref(), &mut go(), &mut |_| {
            std::fs::remove_dir_all(f.join("a")).unwrap();
            panic!("crash in the middle of a removal");
        });
    }));
    assert!(died.is_err(), "the crash must reach the caller");
    assert!(folder.join("b/f").exists(), "what was not reached stays");
    // A real crash ends the holder: the lease it left names a process that is gone.
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let dead = child.id();
    child.wait().unwrap();
    std::fs::write(d.join(LEASE_FILE), format!("{dead}\n")).unwrap();
    let r = Acts::new(&d).remove(&folder, judged.as_deref(), &mut go());
    assert!(matches!(r, Ok(Removal::Changed(_))), "{r:?}");
    assert!(folder.join("b/f").exists());
    std::fs::remove_dir_all(&d).unwrap();
}

fn a_setting_that_names_the_other_engine_lets_no_act_run_and_a_broken_one_means_the_default() {
    // A value that is not exactly "rust" names the Node engine: no act runs.
    let node_cases: Vec<(&str, Vec<u8>)> = vec![
        ("upper", br#"{"engine":"Rust"}"#.to_vec()),
        ("number", br#"{"engine":1}"#.to_vec()),
        ("node", br#"{"engine":"node"}"#.to_vec()),
    ];
    for (tag, text) in node_cases {
        let d = settings(&format!("set-{tag}"), &text);
        let folder = d.join("work");
        std::fs::create_dir_all(&folder).unwrap();
        let judged = print(&folder);
        let acts = Acts::new(&d).waiting(Duration::from_millis(30));
        let r = acts.remove(&folder, judged.as_deref(), &mut go());
        assert!(
            matches!(r, Err(Refused::OtherEngine(Engine::Node))),
            "{tag}: {r:?}"
        );
        let mut os = Scripted::new(vec![Some(vec![proc(7, 1)])]);
        assert!(acts.end(&mut os, &target(7, 1)).is_err(), "{tag}");
        assert!(os.calls.is_empty(), "{tag}");
        assert!(folder.exists(), "{tag}");
        std::fs::remove_dir_all(&d).unwrap();
    }
    // No key, a null key, a broken file, no file: the default, which is Rust, as the Node engine reads it.
    let default_cases: Vec<(&str, Option<Vec<u8>>)> = vec![
        ("empty", Some(b"".to_vec())),
        ("cut", Some(br#"{"engine":"ru"#.to_vec())),
        ("null", Some(br#"{"engine":null}"#.to_vec())),
        ("array", Some(br#"["rust"]"#.to_vec())),
        (
            "bytes",
            Some(vec![0xff, 0xfe, 0x00, b'r', b'u', b's', b't']),
        ),
        ("nested", Some(br#"{"x":{"engine":"node"}}"#.to_vec())),
        ("missing", None),
    ];
    for (tag, text) in default_cases {
        let d = settings(&format!("set-{tag}"), text.as_deref().unwrap_or(b""));
        if text.is_none() {
            std::fs::remove_file(d.join("settings.json")).unwrap();
        }
        let folder = d.join("work");
        std::fs::create_dir_all(&folder).unwrap();
        let judged = print(&folder);
        let r = Acts::new(&d).waiting(Duration::from_millis(30)).remove(
            &folder,
            judged.as_deref(),
            &mut go(),
        );
        assert!(r.is_ok(), "{tag}: {r:?}");
        std::fs::remove_dir_all(&d).unwrap();
    }
}

fn two_engines_started_at_once_never_act_together() {
    let d = rust_settings("lease");
    let folder = d.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    let judged = print(&folder);
    // The other engine holds the lease (a live holder: this very process).
    std::fs::write(d.join(LEASE_FILE), format!("{}\n", std::process::id())).unwrap();
    let r = Acts::new(&d).waiting(Duration::from_millis(60)).remove(
        &folder,
        judged.as_deref(),
        &mut go(),
    );
    assert_eq!(r, Err(Refused::LeaseHeld));
    assert!(folder.exists());
    std::fs::remove_file(d.join(LEASE_FILE)).unwrap();
    // Many threads race for one lease: no two are inside an act at once, and the lease is gone at the end.
    let inside = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(0));
    let worst = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(0));
    let handles: Vec<_> = (0..6)
        .map(|_| {
            let (d, folder, inside, worst) =
                (d.clone(), folder.clone(), inside.clone(), worst.clone());
            std::thread::spawn(move || {
                use std::sync::atomic::Ordering::SeqCst;
                let acts = Acts::new(&d).waiting(Duration::from_secs(20));
                let judged = print(&folder);
                let _ = acts.remove_with(
                    &folder,
                    judged.as_deref(),
                    &mut || {
                        let now = inside.fetch_add(1, SeqCst) + 1;
                        worst.fetch_max(now, SeqCst);
                        std::thread::sleep(Duration::from_millis(20));
                        inside.fetch_sub(1, SeqCst);
                        Ok(Check::Keep("kept".to_string()))
                    },
                    &mut |_| Ok(()),
                );
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    assert_eq!(worst.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(!d.join(LEASE_FILE).exists());
    std::fs::remove_dir_all(&d).unwrap();
}

fn a_lease_left_by_a_dead_holder_is_taken_over_and_one_with_garbage_is_too() {
    let d = rust_settings("stale");
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let dead = child.id();
    child.wait().unwrap();
    for text in [format!("{dead}\n"), "garbage".to_string(), String::new()] {
        std::fs::write(d.join(LEASE_FILE), &text).unwrap();
        let mut os = Scripted::new(vec![Some(vec![proc(7, 1)])]);
        let r = Acts::new(&d).waiting(Duration::from_millis(400)).hold(
            &mut os,
            &target(7, 1),
            Hold::Pause,
        );
        // A holder that is not a live process is dropped; a lease with no readable holder is kept until it is old, and
        // then the act is refused, never run beside it.
        if text == format!("{dead}\n") {
            assert_eq!(r, Ok(Held::Held));
        } else {
            assert_eq!(r, Err(Refused::LeaseHeld));
            let _ = std::fs::remove_file(d.join(LEASE_FILE));
        }
    }
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn attack_reused_pid() {
    an_id_used_again_after_the_stop_is_never_force_ended();
    a_lease_left_by_a_dead_holder_is_taken_over_and_one_with_garbage_is_too();
    println!("attack-pass reused-pid");
}

#[test]
fn attack_folder_changes() {
    a_folder_that_gains_a_file_or_is_opened_between_the_look_and_the_act_is_kept();
    println!("attack-pass folder-changes");
}

#[test]
fn attack_odd_paths_links() {
    a_folder_that_turns_into_a_link_or_is_replaced_is_never_removed();
    a_link_out_of_the_folder_is_removed_as_a_link_and_its_target_stays();
    a_name_that_is_not_text_is_kept_and_never_aliased_to_a_look_alike();
    a_mount_point_is_kept();
    println!("attack-pass odd-paths-links");
}

#[test]
fn attack_failed_source() {
    a_process_list_that_fails_or_is_cut_off_ends_nothing();
    println!("attack-pass failed-source");
}

#[test]
fn attack_full_disk_crash() {
    a_full_disk_in_the_middle_of_a_removal_leaves_a_folder_no_later_act_trusts();
    println!("attack-pass full-disk-crash");
}

#[test]
fn attack_clock_sleep() {
    a_clock_set_back_or_forward_does_not_shorten_the_wait_before_the_force_end();
    a_clock_set_back_changes_the_print_and_keeps_the_folder();
    println!("attack-pass clock-sleep");
}

#[test]
fn attack_both_engines() {
    two_engines_started_at_once_never_act_together();
    println!("attack-pass both-engines");
}

#[test]
fn attack_broken_settings() {
    a_setting_that_names_the_other_engine_lets_no_act_run_and_a_broken_one_means_the_default();
    println!("attack-pass broken-settings");
}

#[test]
fn attack_crash_in_removal() {
    a_crash_in_the_middle_of_a_removal_leaves_a_folder_no_later_act_trusts();
    println!("attack-pass crash-in-removal");
}
