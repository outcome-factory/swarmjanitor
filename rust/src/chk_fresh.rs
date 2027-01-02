//! The `fresh-install` check: a normal install of the newest release where Swarm Janitor never was (a made-up home
//! folder), one finished item planted, and whether the engine cleared it with no question on screen within 10 minutes.
//! Each reading is one line of `results.jsonl`: `{"at","check":"fresh-install","ok":<bool>,"reason":"<why>"}`.
//! A failed install, an install that asks, and an item left standing after 10 minutes each write `ok` false.
//! The real steps (`RealSteps`) run only on a Mac; the reading itself (`reading`, `run_with`) is pure and tested.

use crate::fullpass::append_line;
use crate::log::{iso, json_string};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const CHECK: &str = "fresh-install";
/// The item must be cleared this soon after the install ends.
pub const LIMIT_MS: i64 = 10 * 60_000;
/// A scheduled run reads at most once in this time: an install is heavy.
pub const EVERY_MS: i64 = 24 * 60 * 60_000;
/// Where the release is fetched from.
const ORIGIN: &str = "https://github.com/outcome-factory/swarmjanitor.git";

/// Where a Mac keeps node; launchd's PATH (`/usr/bin:/bin:/usr/sbin:/sbin`) holds none of them.
const NODE_DIRS: [&str; 2] = ["/usr/local/bin", "/opt/homebrew/bin"];

/// The first `node` that `exists`, looked for in the folders of `path` and then in `NODE_DIRS`.
pub fn find_node(path: &str, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    path.split(':')
        .filter(|d| !d.is_empty())
        .chain(NODE_DIRS)
        .map(|d| Path::new(d).join("node"))
        .find(|p| exists(p))
}

/// How the install of the newest release ended.
#[derive(Debug, PartialEq)]
pub enum Install {
    Done,
    Failed(String),
    /// It waited for an answer (a question on screen or on its input), or ran past the limit.
    Asked,
}

/// The four steps of one reading.
pub trait Steps {
    fn install(&mut self) -> Install;
    fn plant(&mut self) -> Result<(), String>;
    /// Seconds until the planted item was cleared, or `None` when it stood after `limit_ms`.
    fn cleared(&mut self, limit_ms: i64) -> Option<i64>;
    /// Stops what the check started and removes its folder; runs on every ending.
    fn cleanup(&mut self);
}

/// `(ok, reason)` of one run of the steps.
pub fn reading(steps: &mut dyn Steps) -> (bool, String) {
    let out = match steps.install() {
        Install::Failed(why) => (false, format!("install failed: {why}")),
        Install::Asked => (false, "install asked a question".to_string()),
        Install::Done => match steps.plant() {
            Err(why) => (false, format!("plant failed: {why}")),
            Ok(()) => match steps.cleared(LIMIT_MS) {
                Some(s) => (true, format!("cleared in {s}s")),
                None => (
                    false,
                    "the planted item was not cleared in 10 minutes".to_string(),
                ),
            },
        },
    };
    steps.cleanup();
    out
}

/// The line of a reading, with its newline.
pub fn render(at_ms: i64, ok: bool, reason: &str) -> String {
    let mut out = format!(
        "{{\"at\":\"{}\",\"check\":\"{CHECK}\",\"ok\":{ok},\"reason\":",
        iso(at_ms)
    );
    json_string(reason, &mut out);
    out.push_str("}\n");
    out
}

/// The `at` of the newest `fresh-install` line of `text`.
pub fn last_at(text: &str) -> Option<i64> {
    text.lines()
        .filter(|l| l.contains("\"check\":\"fresh-install\""))
        .filter_map(|l| {
            let rest = &l[l.find("\"at\":\"")? + 6..];
            crate::cli::parse_iso(&rest[..rest.find('"')?])
        })
        .max()
}

/// Whether a scheduled run reads now: none yet, or the newest is over a day old.
pub fn due(dir: &Path, now_ms: i64) -> bool {
    let text = std::fs::read_to_string(dir.join("results.jsonl")).unwrap_or_default();
    last_at(&text).is_none_or(|at| now_ms - at >= EVERY_MS)
}

/// Runs the check over settings folder `dir`; gives the line written (none when a scheduled run is not due).
pub fn run_with(dir: &Path, now_ms: i64, args: &[String], steps: &mut dyn Steps) -> Vec<String> {
    if args.iter().any(|a| a == "--scheduled") && !due(dir, now_ms) {
        return Vec::new();
    }
    let (ok, reason) = reading(steps);
    let line = render(now_ms, ok, &reason);
    append_line(dir, &line);
    vec![line]
}

pub fn run(dir: &Path, now_ms: i64, args: &[String]) -> Vec<String> {
    run_with(dir, now_ms, args, &mut RealSteps::new())
}

/// The real steps, on a Mac: a made-up home folder, the newest release cloned into it, `setup` run there with no
/// input, the engine started there, and an orphan headless browser (a finished item of the engine's rules) planted.
pub struct RealSteps {
    root: PathBuf,
    engine: Option<std::process::Child>,
    planted: Option<u32>,
}

impl RealSteps {
    pub fn new() -> Self {
        let root = std::env::temp_dir().join(format!("sj-fresh-install-{}", std::process::id()));
        RealSteps {
            root,
            engine: None,
            planted: None,
        }
    }
    fn home(&self) -> PathBuf {
        self.root.join("home")
    }
    fn app(&self) -> PathBuf {
        self.root.join("app")
    }
    /// The command to run `bin/swarmjanitor.mjs` with node, or `None` when node is nowhere.
    fn node(&self, args: &[&str]) -> Option<Command> {
        let path = std::env::var("PATH").unwrap_or_default();
        let node = find_node(&path, &|p| p.is_file())?;
        let dir = node.parent().unwrap_or(Path::new("/usr/local/bin"));
        let mut c = Command::new(&node);
        c.env("PATH", format!("{}:/usr/bin:/bin", dir.display()));
        c.arg(self.app().join("bin/swarmjanitor.mjs"))
            .args(args)
            .env("HOME", self.home())
            .current_dir(self.app())
            .stdin(Stdio::null());
        Some(c)
    }
}

impl Default for RealSteps {
    fn default() -> Self {
        Self::new()
    }
}

fn out_of(c: &mut Command) -> Result<String, String> {
    let o = c.output().map_err(|e| e.kind().to_string())?;
    if o.status.success() {
        Ok(String::from_utf8_lossy(&o.stdout).to_string())
    } else {
        Err(format!("exit {}", o.status.code().unwrap_or(-1)))
    }
}

impl Steps for RealSteps {
    fn install(&mut self) -> Install {
        let _ = std::fs::remove_dir_all(&self.root);
        if std::fs::create_dir_all(self.home()).is_err() {
            return Install::Failed("no folder".into());
        }
        let tags = match out_of(Command::new("git").args([
            "ls-remote",
            "--tags",
            "--refs",
            "--sort=-v:refname",
            ORIGIN,
        ])) {
            Ok(t) => t,
            Err(e) => return Install::Failed(format!("tags: {e}")),
        };
        let Some(tag) = tags
            .lines()
            .next()
            .and_then(|l| l.split("refs/tags/").nth(1))
        else {
            return Install::Failed("no release".into());
        };
        let app = self.app();
        if let Err(e) = out_of(
            Command::new("git")
                .args(["clone", "-q", "--depth", "1", "--branch", tag, ORIGIN])
                .arg(&app),
        ) {
            return Install::Failed(format!("clone: {e}"));
        }
        let Some(mut setup) = self.node(&["setup"]) else {
            return Install::Failed(
                "node is not installed (not found in PATH, /usr/local/bin or /opt/homebrew/bin)"
                    .into(),
            );
        };
        let mut child = match setup.stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            Ok(c) => c,
            Err(e) => return Install::Failed(format!("setup did not start: {}", e.kind())),
        };
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(s)) if s.success() => return Install::Done,
                Ok(Some(s)) => {
                    return Install::Failed(format!("setup exit {}", s.code().unwrap_or(-1)))
                }
                Ok(None) if start.elapsed() > Duration::from_millis(LIMIT_MS as u64) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Install::Asked;
                }
                Ok(None) => std::thread::sleep(Duration::from_secs(1)),
                Err(_) => return Install::Failed("wait".into()),
            }
        }
    }

    fn plant(&mut self) -> Result<(), String> {
        let browser = self
            .root
            .join("Chromium.app/Contents/MacOS/chrome-headless-shell");
        let profile = self.root.join("finished-profile");
        // The shell ends at once, so launchd takes the browser over: the item has no owner.
        let script = "exec -a \"$1\" sleep 600 </dev/null >/dev/null 2>&1 & echo $!";
        let argv0 = format!(
            "{} --headless=new --user-data-dir={}",
            browser.display(),
            profile.display()
        );
        let pid = out_of(Command::new("/bin/bash").args(["-c", script, "_", &argv0]))?;
        self.planted = pid.trim().parse().ok();
        let mut run = self
            .node(&["run"])
            .ok_or_else(|| "node is not installed".to_string())?;
        let engine = run
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.kind().to_string())?;
        self.engine = Some(engine);
        self.planted
            .map(|_| ())
            .ok_or_else(|| "no process".to_string())
    }

    fn cleared(&mut self, limit_ms: i64) -> Option<i64> {
        let pid = self.planted?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(limit_ms as u64) {
            let stat =
                out_of(Command::new("/bin/ps").args(["-o", "stat=", "-p", &pid.to_string()]))
                    .unwrap_or_default();
            let stat = stat.trim();
            if stat.is_empty() || stat.starts_with('T') || stat.starts_with('Z') {
                return Some(start.elapsed().as_secs() as i64);
            }
            std::thread::sleep(Duration::from_secs(5));
        }
        None
    }

    fn cleanup(&mut self) {
        if let Some(pid) = self.planted.take() {
            let _ = Command::new("/bin/kill")
                .args(["-9", &pid.to_string()])
                .output();
        }
        if let Some(mut e) = self.engine.take() {
            let _ = e.kill();
            let _ = e.wait();
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
