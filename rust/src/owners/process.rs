//! Who owns a process, from one process list alone (no record is read). Port of `src/owners/process.mjs`.
//!
//!   yes       its session process is gone, or its parent is gone (parent pid 1, or a parent not in the list)
//!   no        its parent process runs
//!   not mine  the process is not in the list (it vanished: never over)

use super::{Answer, Item};
use crate::types::Process;
use std::collections::HashMap;

/// Where macOS keeps the programs launchd starts and owns (a service, an XPC helper).
const SYSTEM_PREFIXES: [&str; 5] = [
    "/System/",
    "/usr/libexec/",
    "/usr/sbin/",
    "/sbin/",
    "/Library/Apple/",
];

pub struct ProcessOwner {
    ppid_of: HashMap<i32, i32>,
    system: std::collections::HashSet<i32>,
}

impl ProcessOwner {
    pub fn new(procs: &[Process]) -> ProcessOwner {
        ProcessOwner {
            ppid_of: procs.iter().map(|p| (p.pid, p.ppid)).collect(),
            system: procs
                .iter()
                .filter(|p| p.ppid == 1 && SYSTEM_PREFIXES.iter().any(|x| p.command.starts_with(x)))
                .map(|p| p.pid)
                .collect(),
        }
    }

    pub fn ask(&self, item: &Item) -> Answer {
        let Some(pid) = item.pid else {
            return Answer::NotMine;
        };
        let Some(&ppid) = self.ppid_of.get(&pid) else {
            return Answer::NotMine;
        };
        if item
            .session_pid
            .is_some_and(|s| !self.ppid_of.contains_key(&s))
        {
            return Answer::yes_because("its session process is gone");
        }
        if self.system.contains(&pid) {
            return Answer::no("launchd starts it and runs it");
        }
        if ppid <= 1 || !self.ppid_of.contains_key(&ppid) {
            return Answer::yes_because("its parent process is gone");
        }
        Answer::no("its parent process runs")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: i32, ppid: i32, command: &str) -> Process {
        Process {
            pid,
            ppid,
            command: command.to_string(),
            ..Process::default()
        }
    }

    fn item(pid: i32, session_pid: Option<i32>) -> Item {
        Item {
            pid: Some(pid),
            session_pid,
            ..Item::default()
        }
    }

    #[test]
    fn a_system_program_of_launchd_is_kept_and_a_loose_one_is_not() {
        let list = [
            proc(1, 0, "/sbin/launchd"),
            proc(80, 1, "/System/Library/Foo.xpc/Contents/MacOS/Foo"),
            proc(81, 1, "/usr/libexec/helpd"),
            proc(84, 1, "/bin/sleep"),
            proc(86, 999, "/usr/libexec/helpd"),
        ];
        let o = ProcessOwner::new(&list);
        assert_eq!(
            o.ask(&item(80, None)),
            Answer::no("launchd starts it and runs it")
        );
        assert_eq!(
            o.ask(&item(81, None)),
            Answer::no("launchd starts it and runs it")
        );
        assert_eq!(
            o.ask(&item(84, None)),
            Answer::yes_because("its parent process is gone")
        );
        assert_eq!(
            o.ask(&item(86, None)),
            Answer::yes_because("its parent process is gone")
        );
        assert_eq!(
            o.ask(&item(80, Some(40))),
            Answer::yes_because("its session process is gone")
        );
    }
}
