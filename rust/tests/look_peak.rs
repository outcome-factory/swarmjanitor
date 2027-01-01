//! A look at the process list with a board that holds many runs stays within the memory the 5 MB bar leaves it
//! (docs/rust.md). The board's records file holds the runs and tickets of a busy board (30,000 of each), and the list
//! holds processes started from run folders of that board, so the rules that ask the board run. The records go into
//! hashes as they are read: no step of the look holds the rows, and none copies them.
#![cfg(target_os = "macos")]

use std::process::Command;
use swarmjanitor::fullpass::{Own, PassPeak};
use swarmjanitor::lookloop::{LookSource, Readers};
use swarmjanitor::settings::BoardSetting;
use swarmjanitor::types::{OwnerAnswer, Process};

/// Runs and tickets in the records file.
const ROWS: usize = 30_000;
/// The most a look may add to the footprint: the hashes of the board, the list and its judging, with room (before the records went into hashes at once, the same look added 18.8 MB).
const ROOM_BYTES: u64 = 2_500_000;

#[test]
fn a_look_over_a_board_of_30000_runs_adds_under_two_and_a_half_megabytes() {
    let dir = std::env::temp_dir().join(format!("sj-look-peak-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("board.db");
    let sql = format!(
        "create table runs(id text, state text); create table tickets(id text, stage text); \
         with recursive n(i) as (select 0 union all select i + 1 from n where i < {last}) \
         insert into runs select 'OSS-' || (10000 + i) || '-1798802514312-' || i, \
         case when i % 7 = 0 then 'running' else 'done' end from n; \
         with recursive n(i) as (select 0 union all select i + 1 from n where i < {last}) \
         insert into tickets select 'OSS-' || (10000 + i), case when i % 5 = 0 then 'open' else 'done' end from n;",
        last = ROWS - 1
    );
    let made = Command::new("python3")
        .args(["-I", "-c", "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); c.executescript(sys.argv[2]); c.commit()"])
        .arg(&db)
        .arg(&sql)
        .output()
        .expect("python3 builds the test records file");
    assert!(made.status.success(), "{made:?}");
    let facts = dir.join("facts.json");
    std::fs::write(&facts, include_str!("../../src/facts.json")).unwrap();
    std::fs::write(dir.join("rules.json"), "{}").unwrap();
    let boards = vec![BoardSetting {
        db: db.to_string_lossy().into_owned(),
        worktrees: "/made/up/wt".into(),
        work: Some("/made/up/work".into()),
    }];
    let src = LookSource::new(Some(facts), 501)
        .with_home(Some("/made/up/h".into()))
        .with_clock(3_600_000, vec!["/tmp".into()])
        .with_readers(Readers {
            launchd: |_| Some(Default::default()),
            ..Readers::default()
        })
        .with_settings(&dir, boards);
    // Processes that run from run folders of the board: a finished run's app and a live run's.
    let all: Vec<Process> = (0..300)
        .map(|n| Process {
            pid: 40_000 + n,
            ppid: 1,
            uid: 501,
            started_ms: 0,
            command: format!(
                "/made/up/wt/OSS-{}-1798802514312-{}/app/server",
                10_000 + n,
                n
            ),
            ..Process::default()
        })
        .collect();
    let before = swarmjanitor::footprint_bytes().map_or(0, |(now, _)| now);
    let mut peak = PassPeak(Own);
    peak.begin();
    let mut acted = 0;
    src.judge_processes_with(&[], all, &mut |_| OwnerAnswer::Unknown, &mut |_, _| {
        acted += 1
    });
    let added = peak.end().saturating_sub(before);
    println!("look-peak added {added} bytes over a board of {ROWS} runs, {acted} acts");
    assert!(acted > 0, "the rules that ask the board did not run");
    assert!(
        added <= ROOM_BYTES,
        "a look over a board of {ROWS} runs added {added} bytes"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
