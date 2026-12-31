//! A restart takes what changed while the engine was off from the event history, and counts everything as lost
//! whenever it cannot (`src/replay.rs`).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use swarmjanitor::replay::{self, Full, History, Mark};

const DB: [u8; 16] = [7; 16];

fn db(_: u64) -> Option<[u8; 16]> {
    Some(DB)
}

/// A temp folder with `root/{a,b,c/d}` and a place for the state file outside the root.
fn scene(tag: &str) -> (PathBuf, String, PathBuf) {
    let base = fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("sj-replay-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    for d in ["root/a", "root/b", "root/c/d"] {
        fs::create_dir_all(base.join(d)).unwrap();
    }
    let root = base.join("root").to_str().unwrap().to_string();
    (base.clone(), root, base.join(replay::STATE_FILE))
}

fn mark_of(root: &str, event_id: u64) -> Mark {
    Mark {
        event_id,
        roots: replay::roots_now(&[root.to_string()], &db).unwrap(),
    }
}

/// Saves the mark of `root` as good for `event_id`.
fn saved(file: &Path, root: &str, event_id: u64) {
    replay::save(file, &mark_of(root, event_id)).unwrap();
}

/// `resume` over a history that names `changed`, or fails as given.
fn resume(
    file: &Path,
    root: &str,
    history: Result<Vec<String>, Full>,
) -> Result<Vec<String>, Full> {
    replay::resume(file, &[root.to_string()], &db, 100, &mut |_, _| {
        history.clone()
    })
}

#[test]
fn a_crash_before_the_save_replays_from_the_older_id() {
    let (base, root, file) = scene("crash");
    saved(&file, &root, 10);
    // A walk that never ends saves nothing, so every later start asks from the same id.
    for _ in 0..2 {
        let mut asked = 0;
        let got = replay::resume(
            &file,
            std::slice::from_ref(&root),
            &db,
            100,
            &mut |under, since| {
                asked = since;
                assert_eq!(under, vec![root.clone()]);
                Ok(Vec::new())
            },
        );
        assert_eq!((got, asked), (Ok(Vec::new()), 10));
    }
    // A save that fails part way leaves the old file whole: it is replaced by a rename.
    assert_eq!(replay::load(&file).unwrap().event_id, 10);
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn each_fault_of_the_history_is_a_loss() {
    for (flags, why) in [
        (0x01, Full::MustScanSubDirs),
        (0x01 | 0x02, Full::Dropped),
        (0x01 | 0x04, Full::Dropped),
        (0x08, Full::IdsWrapped),
        (0x20, Full::RootChanged),
        (0x40, Full::Mount),
        (0x80, Full::Mount),
    ] {
        let mut h = History::new(vec!["/r".to_string()]);
        assert!(h.push("/r/a", flags), "flags {flags:#x}");
        assert_eq!(h.end(), Err(why), "flags {flags:#x}");
    }
    let mut h = History::new(vec!["/r".to_string()]);
    assert!(!h.push("/r/a/", 0));
    assert!(!h.push("/elsewhere", 0));
    assert!(!h.push("/rx", 0));
    assert!(h.push("", 0x10), "history done");
    assert_eq!(h.end(), Ok(vec!["/r/a".to_string()]));
    let mut h = History::new(vec!["/r".to_string()]);
    for i in 0..=swarmjanitor::events::MAX_DIRTY {
        h.push(&format!("/r/{i}"), 0);
    }
    assert_eq!(h.end(), Err(Full::TooMany));
}

#[test]
fn a_state_that_cannot_be_trusted_gives_no_history() {
    let (base, root, file) = scene("trust");
    let ask = |file: &Path| resume(file, &root, Ok(Vec::new()));

    assert_eq!(ask(&file), Err(Full::NoState));
    saved(&file, &root, 0);
    assert_eq!(ask(&file), Err(Full::NoState));
    // An id past the newest one: the ids started again.
    saved(&file, &root, 101);
    assert_eq!(ask(&file), Err(Full::IdsWrapped));

    saved(&file, &root, 10);
    let other = |_: u64| Some([8u8; 16]);
    let none = |_: u64| None;
    let roots = [root.clone()];
    let two = [root.clone(), format!("{root}/a")];
    type Db<'a> = &'a dyn Fn(u64) -> Option<[u8; 16]>;
    for (database, roots, why) in [
        (&other as Db, &roots[..], Full::Database),
        (&none, &roots[..], Full::NoDatabase),
        (&db, &two[..], Full::Roots),
    ] {
        let got = replay::resume(&file, roots, database, 100, &mut |_, _| {
            panic!("the history is not asked for")
        });
        assert_eq!(got, Err(why));
    }
    // A failure of the replay itself (a flag, a wait too long) is passed on.
    assert_eq!(resume(&file, &root, Err(Full::Timeout)), Err(Full::Timeout));
    // Another folder under the same name is another root.
    fs::rename(&root, base.join("moved")).unwrap();
    fs::create_dir(&root).unwrap();
    assert_eq!(ask(&file), Err(Full::Roots));
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn a_replay_names_the_changed_folders_and_a_loss_names_every_root() {
    let roots = vec!["/r".to_string()];
    let named = replay::dirty(Ok(vec!["/r/a".to_string()]), &roots);
    assert!(named.replayed && !named.rescan && named.lost.is_empty());
    assert_eq!(named.folders, ["/r/a"]);
    let lost = replay::dirty(Err(Full::Dropped), &roots);
    assert!(lost.replayed && lost.rescan && lost.folders.is_empty());
    assert_eq!(lost.lost, roots);
}

#[test]
fn a_damaged_state_file_is_a_loss() {
    let (base, root, file) = scene("damaged");
    saved(&file, &root, 10);
    let good = fs::read(&file).unwrap();
    let mut bad: Vec<Vec<u8>> = vec![Vec::new(), b"not a state file".to_vec()];
    // Cut short anywhere, one byte changed anywhere after the version, or a byte too many.
    bad.extend((1..good.len()).map(|n| good[..n].to_vec()));
    bad.extend((8..good.len()).map(|i| {
        let mut b = good.clone();
        b[i] ^= 1;
        b
    }));
    bad.push([good.as_slice(), b"x"].concat());
    for (i, b) in bad.iter().enumerate() {
        fs::write(&file, b).unwrap();
        assert_eq!(replay::load(&file), Err(Full::Corrupt), "case {i}");
    }
    let mut newer = good.clone();
    newer[4] = replay::VERSION as u8 + 1;
    fs::write(&file, newer).unwrap();
    assert_eq!(replay::load(&file), Err(Full::Version));
    fs::remove_dir_all(&base).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn the_real_history_names_what_changed_while_nothing_listened() {
    let (base, root, file) = scene("real");
    let roots = vec![root.clone()];
    std::thread::sleep(Duration::from_secs(1));
    let mark = replay::mark(&roots).expect("the temp volume keeps a history");
    replay::save(&file, &mark).unwrap();
    // The engine is down: a folder appears and no stream listens.
    let added = Path::new(&root).join("c/d/new");
    fs::create_dir(&added).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let started = replay::start(&file, &roots);
    assert_eq!(started.walk, "replay", "{}", started.why);
    let within = format!("{root}/c/d");
    assert!(
        started.dirty.folders.contains(&within),
        "{:?}",
        started.dirty.folders
    );
    fs::remove_dir_all(&base).unwrap();
}

/// A folder kept before a restart is judged again when it changed while the engine was off, and the folders that did
/// not change keep their verdicts; when the history is lost every folder under the root is judged again.
#[cfg(target_os = "macos")]
#[test]
fn a_folder_changed_while_the_engine_was_off_is_judged_again_and_a_lost_history_judges_all() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use swarmjanitor::events::Dirty;
    use swarmjanitor::index::{Facts, Indexed, INDEX_FILE};
    use swarmjanitor::log::Log;
    use swarmjanitor::run::{self, Judge, WalkJob};
    use swarmjanitor::types::Verdict;

    struct Asked(Rc<RefCell<Vec<String>>>);
    impl Judge for Asked {
        fn begin(&mut self) {}
        fn ask(&mut self, path: &str) -> Verdict {
            self.0.borrow_mut().push(path.to_string());
            // A keep the index holds for a day with no look at the folder.
            Verdict::Keep("an app's own name".to_string())
        }
    }
    impl Facts for Asked {
        fn now_ms(&self) -> i64 {
            swarmjanitor::log::now_ms()
        }
        fn context(&mut self) -> u64 {
            1
        }
        fn owner_mark(&mut self, _: &str, _: Option<&str>) -> u8 {
            0
        }
    }

    let (base, root, _) = scene("judge");
    let settings = base.join("settings");
    fs::create_dir(&settings).unwrap();
    let (mut level, mut rest) = (|| None, |_: Duration| ());
    let mut start = || {
        let asked = Rc::new(RefCell::new(Vec::new()));
        let mut judge = Indexed::new(Asked(asked.clone()), settings.join(INDEX_FILE));
        let mut events = Dirty::default;
        let mut out = Vec::new();
        let job = WalkJob {
            roots: vec![root.clone()],
            scratch_root: None,
            temp_roots: Some(swarmjanitor::foldwalk::TempRoots {
                user_temp: None,
                shared_temp: None,
                backstop: vec![root.clone()],
                scratch_root: None,
                uid: swarmjanitor::current_uid(),
                skip: Vec::new(),
                user_temp_ok: |_| false,
                shared_temp_ok: |_| false,
                next: 0,
            }),
            top_names: None,
            every_turns: 900,
            cache_file: Some(settings.join("cache.json")),
            owns_cache: false,
            look: None,
            level: &mut level,
            rest: &mut rest,
            events: Some(&mut events),
            judge: Some(&mut judge),
            transcripts: None,
            ask: None,
            look_rules: None,
        };
        run::run_with(&mut Log::new(&mut out), Some(1), Duration::ZERO, Some(job));
        let mut got = asked.borrow().clone();
        got.sort();
        (got, String::from_utf8(out).unwrap())
    };
    let all = ["a", "b", "c"].map(|n| format!("{root}/{n}"));
    let (first, log) = start();
    assert!(
        log.contains("\"walk\":\"lost\",\"why\":\"no stored event id\""),
        "{log}"
    );
    assert_eq!(first, all);
    // Nothing changed while off: every verdict holds.
    std::thread::sleep(Duration::from_secs(2));
    let (idle, log) = start();
    assert!(log.contains("\"walk\":\"replay\""), "{log}");
    assert_eq!(idle, Vec::<String>::new(), "{log}");
    fs::write(Path::new(&root).join("c/d/written"), b"x").unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let (changed, log) = start();
    assert!(log.contains("\"walk\":\"replay\""), "{log}");
    assert_eq!(changed, [format!("{root}/c")], "{log}");
    fs::remove_file(settings.join(replay::STATE_FILE)).unwrap();
    let (lost, log) = start();
    assert!(log.contains("\"walk\":\"lost\""), "{log}");
    assert_eq!(lost, all);
    fs::remove_dir_all(&base).unwrap();
}

/// A start with no stored id keeps the mark of its walk at once, so a restart during that walk replays from it.
#[test]
fn a_lost_start_keeps_the_mark_before_its_walk_ends() {
    let (base, root, file) = scene("keep");
    let started = |f: &Path| {
        let done = replay::resume(f, std::slice::from_ref(&root), &db, 100, &mut |_, _| {
            Ok(Vec::new())
        });
        replay::Started {
            walk: if done.is_ok() { "replay" } else { "lost" },
            why: "",
            dirty: replay::dirty(done, std::slice::from_ref(&root)),
            ms: 0,
        }
    };
    let first = started(&file);
    assert_eq!(first.walk, "lost");
    assert_eq!(
        replay::keep_at_start(&file, &first, Some(&mark_of(&root, 50))).unwrap(),
        true
    );
    // The walk is cut off by a restart: the next start replays from the kept id.
    let again = started(&file);
    assert_eq!(again.walk, "replay");
    assert_eq!(replay::load(&file).unwrap().event_id, 50);
    // A start that replayed keeps its older id, and an id of 0 is never kept.
    assert!(!replay::keep_at_start(&file, &again, Some(&mark_of(&root, 90))).unwrap());
    assert_eq!(replay::load(&file).unwrap().event_id, 50);
    fs::remove_file(&file).unwrap();
    assert!(!replay::keep_at_start(&file, &first, Some(&mark_of(&root, 0))).unwrap());
    assert!(!file.exists());
    fs::remove_dir_all(&base).unwrap();
}
