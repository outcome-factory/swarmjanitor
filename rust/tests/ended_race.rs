//! A process that ends between the process list and the read of its folder is in no folder: it never sets
//! `unreadable_may_be_in`, which would make the judge keep every folder. Runs real short-lived processes against the
//! real kernel calls, so it needs a Mac.
#![cfg(target_os = "macos")]

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use swarmjanitor::lookread::read_processes;
use swarmjanitor::procread::LookReader;
use swarmjanitor::sys::{proc_info, process_gone};

extern "C" {
    fn getuid() -> u32;
}

/// `PROC_PIDVNODEPATHINFO` and the size of its answer, as the reader asks for the working folder.
const PIDVNODEPATHINFO: i32 = 9;
const VNODEPATHINFO_SIZE: usize = 2352;

#[test]
fn an_ended_process_fails_the_read_and_is_named_gone() {
    for _ in 0..50 {
        let mut child = Command::new("/usr/bin/true").spawn().unwrap();
        let pid = child.id() as i32;
        child.wait().unwrap();
        assert!(proc_info(pid, PIDVNODEPATHINFO, 0, VNODEPATHINFO_SIZE).is_none());
        assert!(process_gone(pid), "pid {pid} ended but is not named gone");
    }
}

#[test]
fn a_process_that_is_alive_is_not_named_gone() {
    assert!(!process_gone(std::process::id() as i32));
}

/// Real processes end all through the reads. Another process of this user that the kernel refuses for another
/// reason sets the flag on its own, so a Mac that has one cannot show the race through the flag: then the flag with
/// churn must be what it is without churn.
#[test]
fn processes_that_end_during_the_read_do_not_set_unreadable() {
    // SAFETY: getuid takes no argument and cannot fail.
    let uid = unsafe { getuid() };
    let reads = |n: usize| {
        (0..n)
            .filter(|_| read_processes(uid, &mut LookReader::default()).unreadable_may_be_in)
            .count()
    };
    let quiet = reads(30);
    let stop = Arc::new(AtomicBool::new(false));
    let churn: Vec<_> = (0..4)
        .map(|_| {
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let _ = Command::new("/usr/bin/true").status();
                }
            })
        })
        .collect();
    let busy = reads(200);
    stop.store(true, Ordering::Relaxed);
    for t in churn {
        t.join().unwrap();
    }
    if quiet == 0 {
        assert_eq!(
            busy, 0,
            "{busy} of 200 reads set unreadable_may_be_in while processes ended"
        );
    } else {
        assert_eq!(quiet, 30, "the flag came and went with no process ending");
        assert_eq!(busy, 200, "the flag cleared or came and went under churn");
    }
}
