//! The hourly check "runaway" of the Rust engine: a drill of the stop of a runaway command, on a clock. It plants two
//! harmless programs (`sleep`, each with its own made-up argument), a stand-in for a runaway and one to keep, ends only
//! the runaway through the engine's own end act (`act::Acts::end`: by id and start time, asked to stop, then forced),
//! and looks, 30 seconds at most, whether the runaway is gone and the program to keep still runs. It adds
//! `{"at","check":"runaway","engine":"rust","ok"}` (and `sec`, the seconds the stop took) through
//! `fullpass::append_line`; `ok` is false when the runaway is still there after 30 seconds or when the program to
//! keep was stopped. It runs only while `settings.json` names rust (the act refuses otherwise), starts only its two
//! `sleep` programs, and touches nothing else of the user's. A start that fails writes a line with `ok` false.

use crate::act::{Acts, Ended, RealOs, Target};
use crate::engineswitch::{read_engine, Engine};
use crate::fullpass::append_line;
use crate::log::{iso, json_string};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// The seconds the runaway has to be gone in.
pub const LIMIT_MS: i64 = 30_000;
const POLL_MS: u64 = 100;

/// The line of one drill, with its newline.
pub fn render(at_ms: i64, ok: bool, ms: i64) -> String {
    let mut out = String::from("{\"at\":");
    json_string(&iso(at_ms), &mut out);
    out.push_str(&format!(
        ",\"check\":\"runaway\",\"engine\":\"rust\",\"ok\":{ok},\"sec\":{:.1}}}\n",
        ms as f64 / 1000.0
    ));
    out
}

/// What the drill asks of the system, so a test gives its own.
pub trait Ground {
    /// Starts the two programs; gives the ids of the runaway and of the one to keep.
    fn plant(&mut self) -> Option<(i32, i32)>;
    /// Ends the runaway the way the engine does; false when the act was refused or did not end it.
    fn stop(&mut self, runaway: i32) -> bool;
    fn alive(&mut self, pid: i32) -> bool;
    fn now_ms(&mut self) -> i64;
    fn pause(&mut self);
    /// Ends what the drill planted.
    fn clean_up(&mut self);
}

/// One drill: `(ok, ms)`, the time from the stop to the runaway's end (`LIMIT_MS` when it did not end).
pub fn drill(g: &mut dyn Ground) -> (bool, i64) {
    let Some((runaway, keep)) = g.plant() else {
        g.clean_up();
        return (false, 0);
    };
    let start = g.now_ms();
    let ended = g.stop(runaway);
    let mut gone = ended && !g.alive(runaway);
    while !gone && g.now_ms() - start < LIMIT_MS {
        g.pause();
        gone = !g.alive(runaway);
    }
    let ms = (g.now_ms() - start).min(LIMIT_MS);
    let kept = g.alive(keep);
    g.clean_up();
    (gone && kept, ms)
}

struct Real {
    acts: Acts,
    kids: Vec<Child>,
}

fn sleeper(seconds: &str) -> Option<Child> {
    Command::new("sleep")
        .arg(seconds)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

impl Ground for Real {
    fn plant(&mut self) -> Option<(i32, i32)> {
        // Two different lengths, so the two programs never look alike.
        let runaway = sleeper("301")?;
        let runaway_id = runaway.id() as i32;
        self.kids.push(runaway);
        let keep = sleeper("302")?;
        let keep_id = keep.id() as i32;
        self.kids.push(keep);
        Some((runaway_id, keep_id))
    }

    fn stop(&mut self, runaway: i32) -> bool {
        let started = crate::readings::processes_where(&|_| true)
            .into_iter()
            .find(|p| p.pid == runaway)
            .map(|p| p.started_ms);
        let Some(started_ms) = started else {
            return false;
        };
        let target = Target {
            pid: runaway,
            started_ms,
            was: Vec::new(),
        };
        // The runaway is this program's own child: a thread reaps it as soon as it ends, so it never stays a zombie.
        let Some(i) = self.kids.iter().position(|k| k.id() as i32 == runaway) else {
            return false;
        };
        let mut child = self.kids.remove(i);
        let reaper = std::thread::spawn(move || {
            let _ = child.wait();
        });
        let done = matches!(
            self.acts.end(&mut RealOs, &target),
            Ok(Ended::Stopped | Ended::Forced)
        );
        if done {
            let _ = reaper.join();
        }
        done
    }

    fn alive(&mut self, pid: i32) -> bool {
        crate::sys::signal_alive(pid)
    }

    fn now_ms(&mut self) -> i64 {
        crate::log::now_ms()
    }

    fn pause(&mut self) {
        std::thread::sleep(Duration::from_millis(POLL_MS));
    }

    fn clean_up(&mut self) {
        for mut k in self.kids.drain(..) {
            let _ = k.kill();
            let _ = k.wait();
        }
    }
}

/// The check: one line in `results.jsonl` of `dir`, given back too. Nothing while the setting does not name rust.
pub fn run(dir: &Path, now_ms: i64, _args: &[String]) -> Vec<String> {
    if read_engine(dir) != Engine::Rust {
        return Vec::new();
    }
    let mut real = Real {
        acts: Acts::new(dir),
        kids: Vec::new(),
    };
    let (ok, ms) = drill(&mut real);
    let line = render(now_ms, ok, ms);
    append_line(dir, &line);
    vec![line]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engineswitch::set_engine;

    /// An invented machine: the runaway ends `after` ms past the stop, and the stop may also end the one to keep.
    struct Fake {
        t: i64,
        after: Option<i64>,
        stops_keep: bool,
        stopped_at: Option<i64>,
        cleaned: bool,
    }

    impl Ground for Fake {
        fn plant(&mut self) -> Option<(i32, i32)> {
            Some((10, 11))
        }
        fn stop(&mut self, _: i32) -> bool {
            self.stopped_at = Some(self.t);
            true
        }
        fn alive(&mut self, pid: i32) -> bool {
            match pid {
                10 => self
                    .after
                    .is_none_or(|a| self.t < self.stopped_at.unwrap_or(0) + a),
                _ => !self.stops_keep,
            }
        }
        fn now_ms(&mut self) -> i64 {
            self.t
        }
        fn pause(&mut self) {
            self.t += 1000;
        }
        fn clean_up(&mut self) {
            self.cleaned = true;
        }
    }

    fn fake(after: Option<i64>, stops_keep: bool) -> Fake {
        Fake {
            t: 0,
            after,
            stops_keep,
            stopped_at: None,
            cleaned: false,
        }
    }

    #[test]
    fn only_the_runaway_stopping_within_the_limit_is_ok() {
        let mut g = fake(Some(0), false);
        assert_eq!(drill(&mut g), (true, 0));
        assert!(g.cleaned);
        let mut g = fake(Some(5000), false);
        assert_eq!(drill(&mut g), (true, 5000));
    }

    #[test]
    fn a_stopped_program_to_keep_fails_the_drill() {
        let mut g = fake(Some(0), true);
        assert!(!drill(&mut g).0);
        assert!(g.cleaned);
    }

    #[test]
    fn a_runaway_still_there_after_30_seconds_fails_the_drill() {
        let mut g = fake(None, false);
        assert_eq!(drill(&mut g), (false, LIMIT_MS));
        let mut g = fake(Some(31_000), false);
        assert!(!drill(&mut g).0);
    }

    #[test]
    fn the_line_names_the_check_and_the_reading() {
        let line = render(1_798_156_800_000, false, 1500);
        assert!(
            line.contains("\"check\":\"runaway\",\"engine\":\"rust\",\"ok\":false,\"sec\":1.5}")
        );
        assert!(line.ends_with("}\n"));
    }

    #[test]
    fn a_run_while_the_setting_says_node_writes_nothing() {
        let d = std::env::temp_dir().join(format!("sj-ra-node-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        set_engine(&d, Engine::Node, Duration::from_secs(5)).unwrap();
        assert!(run(&d, 1, &[]).is_empty());
        assert!(!d.join("results.jsonl").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    // Needs the kernel process table of a Mac (the reader is empty on Linux).
    #[cfg(target_os = "macos")]
    #[test]
    fn a_real_drill_ends_only_the_runaway_and_writes_one_ok_line() {
        let d = std::env::temp_dir().join(format!("sj-ra-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        set_engine(&d, Engine::Rust, Duration::from_secs(5)).unwrap();
        let lines = run(&d, 1_798_156_800_000, &[]);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("\"ok\":true"), "{}", lines[0]);
        let text = std::fs::read_to_string(d.join("results.jsonl")).unwrap();
        assert_eq!(text, lines[0]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
