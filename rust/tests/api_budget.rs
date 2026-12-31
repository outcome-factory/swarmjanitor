//! A full turn of the loop stays within the 5 MB bar (docs/rust.md) while the app reads the API. The settings folder holds
//! logs at their full size (about 5 MB each for `engine.log` and `rust.log`, so the scorecard, the help numbers and the
//! counts read every act of the month), a full status file, and the same 30,000 scratch folders as `full_turn_peak.rs`; a
//! reader asks every read, including the action's refusal, as fast as the socket answers for the whole run. The binary's own
//! `full-pass` line gives the peak physical footprint, the number `/usr/bin/time -l` shows. A Mac footprint: the `mac` job of CI.
#![cfg(target_os = "macos")]

use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::process::Command;
use std::time::{Duration, Instant};

const BAR_BYTES: f64 = 5.0 * 1024.0 * 1024.0;
const SCRATCH_FOLDERS: usize = 30_000;
const CACHED: usize = 20_000;

fn field<'a>(line: &'a str, key: &str) -> &'a str {
    let at = line.find(&format!("\"{key}\":")).expect(key) + key.len() + 3;
    let rest = &line[at..];
    &rest[..rest.find([',', '}']).unwrap_or(rest.len())]
}

fn iso(ms: i64) -> String {
    swarmjanitor::log::iso(ms)
}

/// Logs the size the engine rolls them at: lines of the last 30 days, about 5 MB a file.
fn plant_logs(dir: &std::path::Path) {
    let now = swarmjanitor::log::now_ms();
    let month = 30 * 24 * 3_600_000i64;
    let act = |n: i64, process: bool| {
        let at = now - (n * 97_000) % month;
        let (kind, subject, target) = if process {
            (
                "end",
                "process",
                format!("{} (made-up-{} server.js)", 1000 + n % 500, n % 40),
            )
        } else {
            (
                "remove",
                "folder",
                format!("/made/up/folder-{}/work-{n}", n % 900),
            )
        };
        format!(
            "{{\"at\":\"{}\",\"engine\":\"rust\",\"act\":{{\"act\":\"{kind}\",\"subject\":\"{subject}\",\"target\":\"{target}\",\"rule\":\"worktrees\",\"why\":\"made up\",\"maker\":{{\"app\":\"app-{}\",\"company\":\"co-{}\",\"type\":\"editor\",\"source\":\"git\",\"agent\":\"a\",\"session\":\"s\"}},\"done\":true,\"freedBytes\":{},\"freedMb\":{}}}}}\n",
            iso(at),
            n % 30,
            n % 9,
            4096 + n * 13,
            n % 300
        )
    };
    let disk = |n: i64| {
        format!(
            "{{\"at\":\"{}\",\"disk\":{{\"lowestBytes\":{}}}}}\n",
            iso(now - n * 60_000),
            80_000_000_000i64 - n * 1_000_000
        )
    };
    // The Node log is mostly a reading each minute; the Rust log mostly walk and look lines; acts are a few of each.
    let selfline = |n: i64| {
        format!(
            "{{\"at\":\"{}\",\"self\":{{\"rssMb\":40,\"peakMb\":44,\"cpuPct\":0.5}}}}\n",
            iso(now - n * 60_000)
        )
    };
    let walk = |n: i64| {
        format!("{{\"at\":\"{}\",\"engine\":\"rust\",\"event\":\"walk\",\"candidates\":{n},\"keptByReason\":\"owner is alive [worktrees]=12,in use [worktrees]=7\",\"cpuMs\":12}}\n", iso(now - n * 61_000))
    };
    let mut node = String::new();
    let mut rust = String::new();
    let (mut i, mut j) = (0i64, 0i64);
    while node.len() < 5_000_000 {
        node.push_str(&disk(i));
        node.push_str(&selfline(i));
        if i % 12 == 0 {
            node.push_str(&act(i, i % 3 == 0));
        }
        i += 1;
    }
    while rust.len() < 5_000_000 {
        rust.push_str(&walk(j));
        if j % 12 == 0 {
            rust.push_str(&act(j + 100_000, j % 3 == 0));
        }
        j += 1;
    }
    fs::write(dir.join("engine.log"), node).unwrap();
    fs::write(dir.join("rust.log"), rust).unwrap();
    // A status file as full as the engine writes it: 200 rows, and 200 listed folders of each state over all of them.
    let mut rows = Vec::new();
    for r in 0..200 {
        let list = |s: &str| -> String {
            (0..if r < 10 { 20 } else { 0 })
                .map(|i| format!("\"/made/up/{s}/{r}/{i}\""))
                .collect::<Vec<_>>()
                .join(",")
        };
        rows.push(format!(
            "{{\"agent\":\"desktop\",\"session\":\"s-{r}\",\"kind\":\"worktrees\",\"alive\":{},\"counts\":{{\"clearable\":30,\"backstop\":30,\"never\":30,\"kept\":30}},\"bytes\":{{\"clearable\":3000,\"backstop\":3000,\"never\":0,\"kept\":0}},\"sized\":{{\"clearable\":20,\"backstop\":20,\"never\":0,\"kept\":0}},\"clearable\":[{}],\"backstop\":[{}],\"never\":[{}],\"kept\":[{}]}}",
            r % 2,
            list("c"),
            list("b"),
            list("n"),
            list("k")
        ));
    }
    fs::write(
        dir.join("status.json"),
        format!(
            "{{\"at\":\"{}\",\"rows\":[{}]}}\n",
            iso(now),
            rows.join(",")
        ),
    )
    .unwrap();
}

fn ask(sock: &std::path::Path, method: &str, path: &str) -> Option<usize> {
    let mut c = UnixStream::connect(sock).ok()?;
    c.set_read_timeout(Some(Duration::from_secs(20))).ok()?;
    c.write_all(format!("{method} {path} HTTP/1.1\r\nhost: x\r\n\r\n").as_bytes())
        .ok()?;
    let mut text = Vec::new();
    c.read_to_end(&mut text).ok()?;
    Some(text.len())
}

#[test]
fn a_full_turn_peaks_under_five_megabytes_while_the_app_reads_every_path() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let root = std::env::temp_dir().join(format!("sj-budget-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (home, work, tmp) = (root.join("home"), root.join("work"), root.join("tmp"));
    let dir = home.join(".swarmjanitor");
    fs::create_dir_all(&dir).unwrap();
    for r in 0..20 {
        fs::create_dir_all(work.join(format!("repo{r:02}/.git"))).unwrap();
        fs::write(work.join(format!("repo{r:02}/a.txt")), "").unwrap();
    }
    let scratch = tmp.join(format!("claude-{}", swarmjanitor::current_uid()));
    let mut cache = String::from("{\"format\":4,\"roots\":{\"at\":1,\"list\":[]},\"keeps\":[]}\n");
    for g in 0..300 {
        let group = scratch.join(format!("-made-up-home-worktrees-{g:03}"));
        let mut line = format!("{{\"{}\":{{", group.display());
        for s in 0..SCRATCH_FOLDERS / 300 {
            let name = format!("0f3a1c2e-7b4d-4e8a-9c1d-{g:04}{s:08}");
            fs::create_dir_all(group.join(&name)).unwrap();
            if g * 100 + s < CACHED {
                line.push_str(&format!("\"{name}\":1,"));
            }
        }
        if line.ends_with(',') {
            line.pop();
            line.push_str("}}\n");
            cache.push_str(&line);
        }
    }
    fs::write(dir.join("cache.json"), cache).unwrap();
    plant_logs(&dir);

    let mut child = Command::new(env!("CARGO_BIN_EXE_swarmjanitor-rs"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &home)
        .env("CLAUDE_CODE_TMPDIR", &tmp)
        .args(["--dir", dir.to_str().unwrap(), "--walk-root"])
        .arg(&work)
        .args(["--turns", "10"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // The reader: every read, again and again, until the engine ends.
    let sock = dir.join("api.sock");
    let paths = READS;
    let mut answered = 0usize;
    let started = Instant::now();
    while child.try_wait().unwrap().is_none() && started.elapsed() < Duration::from_secs(120) {
        for p in paths {
            let t0 = Instant::now();
            if ask(&sock, "GET", p).is_some() {
                answered += 1;
            }
            if t0.elapsed() > Duration::from_millis(250) {
                println!("{p} took {:?}", t0.elapsed());
            }
        }
        ask(&sock, "POST", "/v1/run");
    }
    let mut text = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    assert!(answered >= 3, "the engine answered {answered} reads");
    let results = fs::read_to_string(dir.join("results.jsonl")).unwrap();
    let pass = results
        .lines()
        .rev()
        .find(|l| l.contains("\"check\":\"full-pass\"") && l.contains("\"engine\":\"rust\""))
        .unwrap_or_else(|| panic!("no full-pass line: {results} {text}"));
    let mb: f64 = field(pass, "mb").parse().unwrap();
    println!("full-turn-peak-with-api {mb} MB, {answered} reads answered");
    assert!(
        mb * 1024.0 * 1024.0 <= BAR_BYTES,
        "a full turn with the API read peaked at {mb} MB: {pass}"
    );
    let _ = fs::remove_dir_all(&root);
}

const READS: [&str; 10] = [
    "/v1/state",
    "/v1/space",
    "/v1/items",
    "/v1/history",
    "/v1/totals",
    "/v1/plan",
    "/v1/counts",
    "/v1/scorecard",
    "/v1/help",
    "/v1/cleared?period=all",
];

/// One test at a time: both measure this process or a child of it.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn every_read_together_adds_under_the_read_budget_and_a_repeat_costs_little() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("sj-measure-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    plant_logs(&dir);
    let mut api = swarmjanitor::api::Api::new(&dir, swarmjanitor::log::now_ms());
    let mut live = swarmjanitor::api::Live::default();
    let before = swarmjanitor::report::Reading::take();
    let cpu_start = swarmjanitor::cpu_ms();
    for p in READS {
        let out = api.handle("GET", p, swarmjanitor::log::now_ms(), &mut live);
        assert_eq!(out.status, 200, "{p}");
    }
    let after = swarmjanitor::report::Reading::take();
    let grew = after.peak.saturating_sub(before.peak);
    println!("all reads: peak grew {grew} bytes");
    assert!(
        grew <= swarmjanitor::api::READ_BUDGET_BYTES,
        "the reads added {grew} bytes at their peak"
    );
    // The same reads again, a moment later: the answers of the log reads are kept while their files stay the same.
    let first_round = swarmjanitor::cpu_ms() - cpu_start;
    let cpu0 = swarmjanitor::cpu_ms();
    for p in READS {
        api.handle("GET", p, swarmjanitor::log::now_ms(), &mut live);
    }
    let again = swarmjanitor::cpu_ms() - cpu0;
    println!("a second round of every read: {again:.1} ms of processor");
    // A slow machine scales both rounds alike: the kept answers must make the second clearly cheaper.
    assert!(
        again < first_round / 3.0,
        "a second round took {again} ms against {first_round} ms the first time"
    );
    let _ = fs::remove_dir_all(&dir);
}
