//! `measure [--dir <settings folder>] [--bin <engine program>] [--later <n>] [--every <seconds>]`: measures the installed light version
//! (the Rust engine) the way launchd starts it, on the real folders, and removes nothing.
//!
//! It copies the saved files of the settings folder (the real `cache.json` too) to a temporary folder, sets the engine
//! setting of the copy to `rust` (so the engine's own cache, its status files and its act paths run as they do live) and
//! starts the installed program on that copy with the installed arguments, `--own-cache yes` among them, and
//! `--no-acts yes` added: the program never ends a process or removes a folder. One run gives the first walk and `--later` (default 5) later walks; a second run on
//! the same copy gives the walk after a restart. For each walk it prints the time, the processor time and the peak
//! memory (physical footprint, the highest of the run so far), then the last walks of the live engine for comparison.
//! The live engine is never touched: its folder is only read.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use swarmjanitor::engineswitch::{set_engine, Engine};

/// Turns between two walks of a measuring run when `--every` is not given (one turn is one second).
const EVERY: u64 = 3;
const PLIST: &str = "Library/LaunchAgents/io.github.swarmjanitor.rust.plist";
/// The installed arguments for a run on the copy: the settings folder swapped for `copy`, and no act allowed.
pub fn measuring_arguments(installed: &[String], copy: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut it = installed.iter().skip(1);
    while let Some(a) = it.next() {
        if a == "--dir" || a == "--no-acts" {
            it.next();
        } else {
            out.push(a.clone());
        }
    }
    out.extend(["--dir", copy, "--no-acts", "yes"].map(String::from));
    out
}

/// Files that belong to a running engine, not to its saved state.
const SKIP_END: [&str; 7] = [".log", ".sock", ".pid", ".lock", ".lease", ".stamp", ".1"];

/// What a walk of the run cost.
#[derive(Debug, Default, PartialEq)]
pub struct Walk {
    pub wall_ms: Option<f64>,
    pub cpu_ms: Option<f64>,
    pub peak_mb: Option<f64>,
    pub first: bool,
}

/// The number after `"key":` in a JSON line.
fn num(line: &str, key: &str) -> Option<f64> {
    let at = line.find(&format!("\"{key}\":"))? + key.len() + 3;
    let rest = &line[at..];
    rest[..rest.find([',', '}']).unwrap_or(rest.len())]
        .parse()
        .ok()
}

/// The walks of a run, in order: the time from each `walk` line of the log, the rest from the `full-pass` line of
/// the same pass in `results.jsonl`.
pub fn walks(log: &str, results: &str) -> Vec<Walk> {
    let wall: Vec<f64> = log
        .lines()
        .filter(|l| l.contains("\"event\":\"walk\""))
        .filter_map(|l| num(l, "ms"))
        .collect();
    let passes: Vec<&str> = results
        .lines()
        .filter(|l| l.contains("\"check\":\"full-pass\"") && l.contains("\"engine\":\"rust\""))
        .collect();
    passes
        .iter()
        .enumerate()
        .map(|(i, l)| Walk {
            wall_ms: wall.get(i).copied(),
            cpu_ms: num(l, "cpuMs"),
            peak_mb: num(l, "mb"),
            first: l.contains("\"first\":true"),
        })
        .collect()
}

/// The program and its arguments from the launchd file text: every `<string>` of `ProgramArguments`.
pub fn program_arguments(plist: &str) -> Vec<String> {
    let Some(at) = plist.find("<key>ProgramArguments</key>") else {
        return Vec::new();
    };
    let rest = &plist[at..];
    let Some(end) = rest.find("</array>") else {
        return Vec::new();
    };
    rest[..end]
        .split("<string>")
        .skip(1)
        .filter_map(|s| s.split("</string>").next())
        .map(|s| s.replace("&amp;", "&"))
        .collect()
}

fn copy_state(from: &Path, to: &Path) -> std::io::Result<usize> {
    fs::create_dir_all(to)?;
    let mut n = 0;
    for e in fs::read_dir(from)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let kind = e.file_type()?;
        if !kind.is_file() || SKIP_END.iter().any(|s| name.ends_with(s)) || name == "results.jsonl"
        {
            continue;
        }
        fs::copy(e.path(), to.join(&name))?;
        n += 1;
    }
    Ok(n)
}

fn print(label: &str, w: &Walk) {
    let f =
        |v: Option<f64>, unit: &str| v.map_or("not read".to_string(), |v| format!("{v:.1} {unit}"));
    println!(
        "{label:<14} time {:>12}   processor {:>12}   peak memory {:>10}",
        f(w.wall_ms.map(|m| m / 1000.0), "s"),
        f(w.cpu_ms.map(|m| m / 1000.0), "s"),
        f(w.peak_mb, "MB"),
    );
}

/// One run of the installed program on the copy. Gives the walks it made.
fn run(
    program: &str,
    args: &[String],
    copy: &Path,
    every: u64,
    turns: u64,
) -> Result<Vec<Walk>, String> {
    let _ = fs::remove_file(copy.join("results.jsonl"));
    let out = Command::new(program)
        .args(args)
        .args([
            "--walk-every",
            &every.to_string(),
            "--turns",
            &turns.to_string(),
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("{program} did not start: {e}"))?;
    let log = String::from_utf8_lossy(&out.stdout);
    let results = fs::read_to_string(copy.join("results.jsonl")).unwrap_or_default();
    Ok(walks(&log, &results))
}

fn main() -> ExitCode {
    let home = std::env::var("HOME").unwrap_or_default();
    let (mut dir, mut bin, mut later, mut every) = (
        PathBuf::from(&home).join(".swarmjanitor"),
        None,
        5u64,
        EVERY,
    );
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match (a.as_str(), args.next()) {
            ("--dir", Some(v)) => dir = PathBuf::from(v),
            ("--bin", Some(v)) => bin = Some(v),
            ("--later", Some(v)) if v.parse::<u64>().is_ok() => later = v.parse().unwrap_or(5),
            ("--every", Some(v)) if v.parse::<u64>().is_ok_and(|n| n > 0) => {
                every = v.parse().unwrap_or(EVERY)
            }
            _ => {
                eprintln!(
                    "usage: measure [--dir <settings folder>] [--bin <program>] [--later <n>] [--every <seconds between walks>]"
                );
                return ExitCode::from(2);
            }
        }
    }
    let plist = fs::read_to_string(PathBuf::from(&home).join(PLIST)).unwrap_or_default();
    let installed = program_arguments(&plist);
    let Some(program) = bin.or_else(|| installed.first().cloned()) else {
        eprintln!("no installed program: give --bin");
        return ExitCode::from(2);
    };
    // The installed arguments, with the settings folder swapped for the copy.
    let copy = std::env::temp_dir().join(format!("sj-measure-{}", std::process::id()));
    let engine_args = measuring_arguments(&installed, &copy.to_string_lossy());
    let _ = fs::remove_dir_all(&copy);
    let files = match copy_state(&dir, &copy) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("the saved files of {} cannot be copied: {e}", dir.display());
            return ExitCode::from(2);
        }
    };
    // The copy names rust, so the own cache runs as it does live; nothing is removed, as `--no-acts yes` forbids every act.
    if let Err(why) = set_engine(&copy, Engine::Rust, std::time::Duration::from_secs(5)) {
        eprintln!("the engine setting of the copy cannot be set to rust ({why}): nothing was run");
        let _ = fs::remove_dir_all(&copy);
        return ExitCode::from(2);
    }
    println!("program {program}; {files} saved files copied; engine setting of the copy: rust, no act runs");
    let first = run(&program, &engine_args, &copy, every, every * later + 1);
    let restart = run(&program, &engine_args, &copy, every, 1);
    let _ = fs::remove_dir_all(&copy);
    let (first, restart) = match (first, restart) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    for (i, w) in first.iter().enumerate() {
        print(
            &if i == 0 {
                "first walk".to_string()
            } else {
                format!("later walk {i}")
            },
            w,
        );
    }
    for w in &restart {
        print("after restart", w);
    }
    if first.len() < 1 + later as usize || restart.is_empty() {
        eprintln!(
            "fewer walks than asked: {} and {}",
            first.len(),
            restart.len()
        );
        return ExitCode::from(1);
    }
    let live = fs::read_to_string(dir.join("results.jsonl")).unwrap_or_default();
    let log = fs::read_to_string(dir.join("rust.log")).unwrap_or_default();
    let tail: Vec<Walk> = walks(&log, &live).into_iter().rev().take(3).collect();
    for w in tail.iter().rev() {
        print("live engine", w);
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_walks_and_the_installed_arguments() {
        let log = "{\"event\":\"walk\",\"cpuMs\":5,\"ms\":1200}\n{\"event\":\"walk\",\"cpuMs\":1,\"ms\":30}\n";
        let res = "{\"check\":\"full-pass\",\"engine\":\"rust\",\"mb\":3.250,\"cpuMs\":900.5,\"cpuShare\":null,\"first\":true}\n{\"check\":\"full-pass\",\"engine\":\"node\",\"mb\":90.0,\"cpuMs\":5.0}\n{\"check\":\"full-pass\",\"engine\":\"rust\",\"mb\":3.5,\"cpuMs\":40.0,\"first\":false}\n";
        let w = walks(log, res);
        assert_eq!(w.len(), 2);
        assert_eq!(
            w[0],
            Walk {
                wall_ms: Some(1200.0),
                cpu_ms: Some(900.5),
                peak_mb: Some(3.25),
                first: true
            }
        );
        assert_eq!(w[1].wall_ms, Some(30.0));
        let p = "<key>ProgramArguments</key>\n<array>\n<string>/x/e</string>\n<string>--dir</string>\n<string>/s</string>\n</array>\n<key>RunAtLoad</key>";
        assert_eq!(program_arguments(p), ["/x/e", "--dir", "/s"]);
        let installed = program_arguments("<key>ProgramArguments</key><array><string>/x/e</string><string>--dir</string><string>/s</string><string>--own-cache</string><string>yes</string><string>--roots-from-cache</string><string>yes</string></array>");
        assert_eq!(
            measuring_arguments(&installed, "/copy"),
            [
                "--own-cache",
                "yes",
                "--roots-from-cache",
                "yes",
                "--dir",
                "/copy",
                "--no-acts",
                "yes"
            ]
        );
    }
}
