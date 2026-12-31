//! `report --since` of the Rust build against the Node build: the same text and the same JSON for the same logs, and
//! the same exit codes. The Rust side runs the command table in this process; the Node side is skipped when no node is here.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use swarmjanitor::cli::{dispatch, Ctx};

fn temp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sj-since-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn put(home: &Path, rel: &str, lines: &[&str]) {
    let p = home.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, lines.join("\n") + "\n").unwrap();
}

fn plant(home: &Path) {
    put(
        home,
        ".swarmjanitor/engine.log",
        &[
            r#"{"at":"2026-12-20T00:10:00.000Z","disk":{"lowestBytes":9000000000}}"#,
            r#"{"at":"2026-12-21T10:00:00.000Z","disk":{"lowestBytes":8000000000}}"#,
            r#"{"at":"2026-12-21T10:00:10.000Z","memorySpell":{"start":"2026-12-21T09:55:00.000Z","end":"2026-12-21T10:00:10.000Z"}}"#,
            r#"{"at":"2026-12-21T11:00:00.000Z","act":{"done":true,"act":"remove","subject":"folder","rule":"cache","target":"/a/b","freedBytes":1073741824}}"#,
            r#"{"at":"2026-12-21T11:30:00.000Z","act":{"done":true,"act":"remove","subject":"folder","rule":"build","target":"/c/d","freedBytes":2147483648}}"#,
            r#"{"at":"2026-12-21T12:00:00.000Z","act":{"done":true,"act":"remove","subject":"folder","rule":"cache","target":"/c/d","freedBytes":5}}"#,
            r#"{"at":"2026-12-21T13:00:00.000Z","act":{"done":true,"act":"end","subject":"process","rule":"orphan","target":"4242 (worker)","freedMb":300,"freedCpuPct":12.5}}"#,
            r#"{"at":"2026-12-21T13:00:20.000Z","act":{"done":true,"act":"end","subject":"process","rule":"orphan","target":"4343 (helper)","freedMb":100,"freedCpuPct":1}}"#,
            r#"{"at":"2026-12-21T13:03:00.000Z","relief":"respawning","name":"/usr/bin/helper --x"}"#,
            r#"{"at":"2026-12-21T14:00:00.000Z","act":{"done":true,"act":"pause","subject":"process","rule":"hot","target":"77 (tool)"}}"#,
            r#"{"at":"2026-12-21T14:00:01.000Z","act":{"done":false,"act":"remove","subject":"folder","rule":"cache","target":"/z"}}"#,
            r#"{"at":"2026-12-21T15:00:00.000Z","alert":true}"#,
            r#"{"at":"2026-12-21T16:00:00.000Z","canary":{"planted":3,"lost":["a"]}}"#,
            r#"{"at":"2026-12-21T16:05:00.000Z","canary":{"planted":2,"lost":[]}}"#,
            r#"{"at":"2026-12-21T17:00:00.000Z","self":{"rssMb":3.5,"cpuPct":0.5}}"#,
            r#"{"at":"2026-12-21T17:01:00.000Z","self":{"rssMb":4.5,"peakMb":6,"cpuPct":1.5}}"#,
            "not json",
        ],
    );
    put(
        home,
        ".swarmjanitor/rust.log",
        &[
            r#"{"at":"2026-12-21T10:00:11.000Z","cpuSpell":{"start":"2026-12-21T09:58:00.000Z","end":"2026-12-21T10:00:11.000Z"}}"#,
            r#"{"at":"2026-12-21T10:00:12.000Z","memorySpell":{"start":"2026-12-21T09:55:01.000Z","end":"2026-12-21T10:00:11.000Z"}}"#,
            r#"{"at":"2026-12-21T18:00:00.000Z","engine":"rust","self":{"rssMb":2,"peakMb":2.5,"cpuPct":0.25}}"#,
            r#"{"at":"2026-12-21T18:01:00.000Z","engine":"rust","self":{"rssMb":3,"cpuPct":0.75}}"#,
            r#"{"at":"2026-12-21T18:02:00.000Z","other":1}"#,
        ],
    );
    put(
        home,
        ".virama/log.jsonl",
        &[
            r#"{"at":"2026-12-15T10:00:00.000Z","action":"verdict","verdict":"hot","cause":"memory"}"#,
            r#"{"at":"2026-12-15T10:04:10.000Z","action":"verdict","verdict":"cool","cause":null}"#,
        ],
    );
}

fn rust(home: &Path, args: &[&str]) -> (i32, String, String) {
    let dir = home.join(".swarmjanitor");
    let c = Ctx {
        dir: &dir,
        now_ms: 1_798_000_000_000,
        metrics_env_off: false,
        ppid: 1,
    };
    let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (mut o, mut e) = (String::new(), String::new());
    let code = dispatch(&a, &c, &mut o, &mut e);
    (code, o, e)
}

fn node(home: &Path, args: &[&str]) -> Option<(i32, String, String)> {
    let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bin/swarmjanitor.mjs");
    let r = Command::new("node")
        .arg(bin)
        .args(args)
        .env("HOME", home)
        .env("SWARMJANITOR_PLATFORM", "darwin")
        .output()
        .ok()?;
    Some((
        r.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&r.stdout).into_owned(),
        String::from_utf8_lossy(&r.stderr).into_owned(),
    ))
}

#[test]
fn the_since_report_equals_nodes_text_and_json() {
    let home = temp("parity");
    plant(&home);
    let cases: [&[&str]; 9] = [
        &["report", "--since", "2026-12-21", "--to", "2026-12-22"],
        &[
            "report",
            "--since",
            "2026-12-21",
            "--to",
            "2026-12-22",
            "--json",
        ],
        &["report", "--since", "2026-12-20", "--to", "2026-12-23"],
        &[
            "report",
            "--since",
            "2026-12-21T12:00:00-05:00",
            "--to",
            "2026-12-22T00:00:00Z",
            "--json",
        ],
        &[
            "report",
            "--since",
            "2026-12-21T09:55:30Z",
            "--to",
            "2026-12-21T10:30:00Z",
        ],
        &["report", "--since", "2026-01-01", "--to", "2026-01-08"],
        &["report", "--since", "2026-12-23", "--to", "2026-12-22"],
        &["report", "--since", "nope"],
        &["report", "--since", "2026-12-21", "--to", "nope"],
    ];
    for args in cases {
        let Some(n) = node(&home, args) else {
            eprintln!("no node here: parity not compared");
            return;
        };
        let r = rust(&home, args);
        assert_eq!((&r.0, &r.1, &r.2), (&n.0, &n.1, &n.2), "args {args:?}");
    }
    let empty = temp("empty");
    for args in [
        &["report", "--since", "2026-12-21", "--to", "2026-12-22"][..],
        &[
            "report",
            "--since",
            "2026-12-21",
            "--to",
            "2026-12-22",
            "--json",
        ][..],
    ] {
        if let Some(n) = node(&empty, args) {
            assert_eq!(rust(&empty, args), n, "{args:?}");
        }
    }
}

#[test]
fn the_since_report_counts_what_the_log_holds() {
    let home = temp("counts");
    plant(&home);
    let (code, out, _) = rust(
        &home,
        &["report", "--since", "2026-12-21", "--to", "2026-12-22"],
    );
    assert_eq!(code, 0);
    assert!(
        out.contains("Memory-hot spells: 1, longest 5 min 10 s"),
        "{out}"
    );
    assert!(out.contains("Lowest free disk: 7.5 GB"), "{out}");
    assert!(
        out.contains("Alerts sent: 2 (stays low or hot 1, canary lost 1)"),
        "{out}"
    );
    assert!(
        out.contains("Canaries lost: 1 of 5 planted in 2 runs"),
        "{out}"
    );
}
