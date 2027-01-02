//! Shows one notification through the system's own `osascript`. The words arrive as arguments of a fixed script, never
//! as script text, so a folder name cannot run as a script. A test run shows none: `cargo test`, `node --test` and the
//! flag `SWARMJANITOR_NO_REAL_NOTIFY=1` all stop it. This file and the two readers named in `tests/no_harm.rs` are
//! the only ones that start a program.

use std::process::{Command, Stdio};

const SCRIPT: [&str; 3] = [
    "on run argv",
    "display notification (item 2 of argv) with title (item 1 of argv)",
    "end run",
];

/// Whether this run is a test: the notice is then never shown.
pub fn under_test() -> bool {
    cfg!(test)
        || std::env::var_os("NODE_TEST_CONTEXT").is_some()
        || std::env::var("SWARMJANITOR_NO_REAL_NOTIFY").is_ok_and(|v| v == "1")
}

/// Shows the notice; `false` when it was not shown (a test run, another system, or no `osascript`).
pub fn show(title: &str, body: &str) -> bool {
    script(&SCRIPT, &[title, body])
}

const QUIT_SCRIPT: [&str; 3] = [
    "on run argv",
    "tell application (item 1 of argv) to quit",
    "end run",
];

/// Asks the open app `name` to quit, as the app's own quit command does (it may still ask to save). The name is an
/// argument of a fixed script. `false` when it was not asked (a test run, another system, or no `osascript`) or the
/// app refused.
pub fn quit_app(name: &str) -> bool {
    script(&QUIT_SCRIPT, &[name])
}

fn script(lines: &[&str], args: &[&str]) -> bool {
    if under_test() || !cfg!(target_os = "macos") {
        return false;
    }
    let mut cmd = Command::new("/usr/bin/osascript");
    for line in lines {
        cmd.arg("-e").arg(line);
    }
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_test_run_shows_nothing() {
        assert!(!super::show("title", "body"));
    }
}
