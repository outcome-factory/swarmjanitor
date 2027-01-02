//! The hourly checks of Swarm Janitor as one program of its own (no Node): `checks run <name|all> [--dir <settings folder>]
//! [--hours <n>] [--scheduled]` and `checks install`. Each check appends its lines to `results.jsonl` and the program
//! prints them. It is a separate process from the watcher, so it adds nothing to the watcher's memory or processor time.
//! Names: finds-finished, outside, scores, space, help, history-hours, splits, day-runs, fresh-install (a scheduled run reads once a day), virama-parity.
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use swarmjanitor::{
    chk_dayruns, chk_finds, chk_fresh, chk_outside, chk_scores, chk_totals, chk_virama, log,
};

const LABEL: &str = "dev.swarmjanitor.checks";
/// The agents of the Node jobs this program replaces: `install` takes them down.
const OLD_LABELS: [&str; 2] = [
    "dev.swarmjanitor.finds-finished",
    "dev.swarmjanitor.outside-check",
];
/// In this order: `history-hours` fills the last finished hour, and `splits` then compares that hour with the logs.
const NAMES: [&str; 10] = [
    "finds-finished",
    "outside",
    "scores",
    "space",
    "help",
    "history-hours",
    "splits",
    "day-runs",
    "fresh-install",
    "virama-parity",
];

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let i = args.iter().position(|a| a == name)?;
    args.get(i + 1)
        .map(String::as_str)
        .filter(|v| !v.starts_with("--"))
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

fn settings_dir(args: &[String]) -> PathBuf {
    flag(args, "--dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(home()).join(".swarmjanitor"))
}

/// The lines of one check. `args` are the flags after `run <name>`.
pub fn run_one(name: &str, dir: &std::path::Path, now: i64, args: &[String]) -> Vec<String> {
    let named = |first: &str| {
        let mut v = vec![first.to_string()];
        v.extend(args.iter().cloned());
        v
    };
    match name {
        "finds-finished" => chk_finds::run(dir, now, &named("finds-finished")),
        "help" => chk_finds::run(dir, now, &named("help")),
        "scores" => chk_scores::run(dir, now, &named("scores")),
        "space" => chk_scores::run(dir, now, &named("space")),
        "splits" => chk_totals::run(dir, now, &named("splits")),
        "history-hours" => chk_totals::run(dir, now, &named("history-hours")),
        "day-runs" => chk_dayruns::run(dir, now),
        "outside" => chk_outside::run(dir, now, args),
        "fresh-install" => chk_fresh::run(dir, now, args),
        "virama-parity" => chk_virama::run(dir, now, args),
        _ => Vec::new(),
    }
}

fn plist(program: &str, log_file: &str) -> String {
    let x = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key><string>{LABEL}</string>\n\t<key>ProgramArguments</key>\n\t<array><string>{}</string><string>run</string><string>all</string><string>--scheduled</string></array>\n\t<key>RunAtLoad</key><true/>\n\t<key>StartInterval</key><integer>3600</integer>\n\t<key>Nice</key><integer>15</integer>\n\t<key>ProcessType</key><string>Background</string>\n\t<key>LowPriorityIO</key><true/>\n\t<key>StandardOutPath</key><string>{}</string>\n\t<key>StandardErrorPath</key><string>{}</string>\n</dict>\n</plist>\n",
        x(program),
        x(log_file),
        x(log_file)
    )
}

fn install() -> ExitCode {
    let home = home();
    let program = std::env::current_exe()
        .ok()
        .and_then(|p| p.to_str().map(str::to_string))
        .unwrap_or_default();
    let file = format!("{home}/Library/LaunchAgents/{LABEL}.plist");
    let _ = std::fs::create_dir_all(format!("{home}/.swarmjanitor"));
    let _ = std::fs::create_dir_all(format!("{home}/Library/LaunchAgents"));
    if std::fs::write(
        &file,
        plist(&program, &format!("{home}/.swarmjanitor/checks.log")),
    )
    .is_err()
    {
        eprintln!("The agent file cannot be written");
        return ExitCode::from(1);
    }
    let uid = Command::new("id")
        .arg("-u")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let domain = format!("gui/{uid}");
    for old in OLD_LABELS {
        let _ = Command::new("launchctl")
            .args(["bootout", &format!("{domain}/{old}")])
            .output();
        let _ = std::fs::remove_file(format!("{home}/Library/LaunchAgents/{old}.plist"));
    }
    let _ = Command::new("launchctl")
        .args(["bootout", &format!("{domain}/{LABEL}")])
        .output();
    if !Command::new("launchctl")
        .args(["bootstrap", &domain, &file])
        .status()
        .is_ok_and(|s| s.success())
    {
        return ExitCode::from(1);
    }
    println!("{{\"installed\":\"{LABEL}\",\"every\":\"1h\"}}");
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("run") => {
            let Some(which) = args.get(1).filter(|a| !a.starts_with("--")) else {
                eprintln!(
                    "usage: checks run <{}|all> [--dir <folder>]",
                    NAMES.join("|")
                );
                return ExitCode::from(2);
            };
            let rest: Vec<String> = args[2..].to_vec();
            let dir = settings_dir(&rest);
            let names: Vec<&str> = if which == "all" {
                NAMES.to_vec()
            } else if NAMES.contains(&which.as_str()) {
                vec![which.as_str()]
            } else {
                eprintln!("unknown check {which}");
                return ExitCode::from(2);
            };
            let mut failed = false;
            for name in names {
                let now = log::now_ms();
                let lines = run_one(name, &dir, now, &rest);
                for l in &lines {
                    print!("{l}");
                    if l.contains("\"ok\":false") || l.contains("\"fault\":true") {
                        failed = true;
                    }
                }
            }
            ExitCode::from(u8::from(failed && flag(&args, "--scheduled").is_none()))
        }
        Some("install") => install(),
        _ => {
            eprintln!("usage: checks run <name|all> [--dir <folder>] [--hours <n>] [--scheduled] | checks install");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::NAMES;

    #[test]
    fn the_fresh_install_check_runs_by_itself_with_the_rest() {
        assert!(NAMES.contains(&"fresh-install"));
        assert!(super::plist("/x/checks", "/x/log")
            .contains("<string>all</string><string>--scheduled</string>"));
    }

    #[test]
    fn the_last_hour_is_filled_before_the_splits_are_compared_with_the_logs() {
        let at = |n: &str| NAMES.iter().position(|x| *x == n).unwrap();
        assert!(at("history-hours") < at("splits"));
    }
}
