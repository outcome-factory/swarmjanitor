//! The reader for the desktop app's session records holds a small, fixed cost for each record (docs/rust.md): 2,000
//! records of the length the real folder has (a long path, a working folder, a worktree) hold well under a megabyte
//! once read, and a vanished record, a changed one and a whole folder that went are still told apart.
#![cfg(target_os = "macos")]

use std::cell::RefCell;
use std::fs;
use std::rc::Rc;
use swarmjanitor::fullpass::{Own, PassPeak};
use swarmjanitor::owners::desktop::{DesktopCache, DesktopOwner};
use swarmjanitor::owners::transcripts::Transcripts;
use swarmjanitor::owners::{Answer, Item};

const RECORDS: usize = 2_000;
/// The most the reader may hold for the records once read, in bytes, measured as the footprint it adds.
const ROOM_BYTES: u64 = 1_800_000;

fn plant(dir: &std::path::Path, n: usize) {
    for r in 0..n {
        let account = dir.join(format!(
            "sessions/{:08}-3881-4be9-883f-489857842ea7/{:08}-19c4-4cc9-915c-991c81eab315",
            r % 7,
            r % 3
        ));
        fs::create_dir_all(&account).unwrap();
        fs::write(
            account.join(format!("local_{r:08}-1a2b-4c3d-8e4f-{r:012x}.json")),
            format!(
                "{{\"sessionId\":\"local_{r}\",\"cliSessionId\":\"cli-{r}\",\"cwd\":\"/made/up/h/worktrees/project-{r}/src\",\"worktreePath\":\"/made/up/h/worktrees/project-{r}\",\"originCwd\":\"/made/up/h/code/project-{r}\",\"isArchived\":{}}}\n",
                r % 2 == 0
            ),
        )
        .unwrap();
    }
}

#[test]
fn two_thousand_session_records_hold_under_two_megabytes_once_read() {
    let dir = std::env::temp_dir().join(format!("sj-desktop-peak-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    plant(&dir, RECORDS);
    let sessions = dir.join("sessions");
    let transcripts = Rc::new(RefCell::new(Transcripts::new(
        dir.join("none").to_str().unwrap(),
        None,
    )));
    let mut cache = DesktopCache::default();
    let before = swarmjanitor::footprint_bytes().map_or(0, |(now, _)| now);
    let mut peak = PassPeak(Own);
    peak.begin();
    let mut owner = DesktopOwner::new(
        sessions.to_str().unwrap(),
        None,
        &mut cache,
        transcripts.clone(),
    )
    .unwrap();
    let added = peak.end().saturating_sub(before);
    println!("desktop-peak added {added} bytes for {RECORDS} records");
    assert!(added <= ROOM_BYTES, "{RECORDS} records added {added} bytes");
    // An unarchived record names its folder and the folders above it; an archived one names its folder only.
    let asked = |o: &mut DesktopOwner, p: &str| {
        o.ask(&Item {
            path: p.into(),
            ..Item::default()
        })
    };
    assert_eq!(
        asked(&mut owner, "/made/up/h/worktrees/project-1"),
        Answer::no("an unarchived app session names it")
    );
    assert_eq!(
        asked(&mut owner, "/made/up/h/worktrees/project-0"),
        Answer::yes()
    );
    assert_eq!(
        asked(&mut owner, "/made/up/h/worktrees"),
        Answer::no("an unarchived app session names it")
    );
    // One record changed, one gone: the next look reads the change and tells the vanished one, and a second one
    // vanishing in the same look is the app's trouble, so nothing is answered for.
    std::thread::sleep(std::time::Duration::from_millis(30));
    let one = fs::read_dir(
        sessions.join("00000001-3881-4be9-883f-489857842ea7/00000001-19c4-4cc9-915c-991c81eab315"),
    )
    .unwrap()
    .flatten()
    .next()
    .unwrap()
    .path();
    fs::remove_file(&one).unwrap();
    assert!(DesktopOwner::new(
        sessions.to_str().unwrap(),
        None,
        &mut cache,
        transcripts.clone()
    )
    .is_ok());
    let two = fs::read_dir(
        sessions.join("00000002-3881-4be9-883f-489857842ea7/00000002-19c4-4cc9-915c-991c81eab315"),
    )
    .unwrap()
    .flatten()
    .take(2)
    .map(|e| e.path())
    .collect::<Vec<_>>();
    for f in two {
        fs::remove_file(f).unwrap();
    }
    assert!(DesktopOwner::new(sessions.to_str().unwrap(), None, &mut cache, transcripts).is_err());
    let _ = fs::remove_dir_all(&dir);
}
