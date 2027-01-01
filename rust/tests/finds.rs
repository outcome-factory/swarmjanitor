//! The kept list of repositories and plain copies (`src/finds.rs`): held for an hour, and never names a folder as
//! what it no longer is.

use std::fs;
use std::path::PathBuf;
use swarmjanitor::find::Found;
use swarmjanitor::finds::{FindCache, FOUND_FILE, MAX_AGE_MS};

fn names(found: &Found) -> Vec<String> {
    // The list keeps the order the folders were met in, which differs from one look to the next.
    let mut all: Vec<String> = (0..found.len()).map(|i| found.get(i)).collect();
    all.sort();
    all
}

#[test]
fn the_kept_list_holds_an_hour_and_drops_what_changed_kind() {
    let base = fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("sj-finds-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let root = base.join("root");
    let repo = root.join("repo");
    let copy = root.join("box/copy");
    for d in [repo.join(".git"), copy.clone()] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(copy.join("readme"), "x").unwrap();
    let roots = vec![root.to_str().unwrap().to_string()];
    let mut top = |_: &str| Some(vec!["readme".to_string()]);
    let mut cache = FindCache::new(base.join(FOUND_FILE));
    let text = |p: &PathBuf| p.to_str().unwrap().to_string();
    let mut get = |cache: &mut FindCache, now| {
        let (found, plain) = cache.get(&roots, Some(&mut top), now);
        let mut plain: Vec<String> = plain.to_pairs().into_iter().map(|p| p.0).collect();
        plain.sort();
        (names(&found), plain)
    };
    let both = (vec![text(&repo)], vec![text(&copy)]);
    assert_eq!(get(&mut cache, 0), both);
    assert_eq!(get(&mut cache, 1), both, "read back from the file");

    let new = root.join("new");
    fs::create_dir_all(new.join(".git")).unwrap();
    assert_eq!(get(&mut cache, MAX_AGE_MS - 1), both, "not looked for yet");
    fs::create_dir(copy.join(".git")).unwrap();
    fs::remove_dir(repo.join(".git")).unwrap();
    assert_eq!(
        get(&mut cache, MAX_AGE_MS - 1),
        (vec![], vec![]),
        "kinds changed"
    );
    let looked = get(&mut cache, MAX_AGE_MS);
    assert!(
        looked.0.contains(&text(&new)) && looked.0.contains(&text(&copy)),
        "{looked:?}"
    );

    // An event names a folder: the copy made in it is in the next list.
    let made = root.join("box/made");
    fs::create_dir_all(&made).unwrap();
    fs::write(made.join("readme"), "x").unwrap();
    cache.note(&[made.to_str().unwrap().to_string()]);
    let named = get(&mut cache, MAX_AGE_MS + 1);
    assert!(named.1.contains(&text(&made)), "{named:?}");

    // A repository an event names is added alone, without a new look: a copy made with no event waits for one.
    let cloned = root.join("cloned");
    fs::create_dir_all(cloned.join(".git")).unwrap();
    let quiet = root.join("box/quiet");
    fs::create_dir_all(&quiet).unwrap();
    fs::write(quiet.join("readme"), "x").unwrap();
    cache.note(&[
        cloned.to_str().unwrap().to_string(),
        format!("{}/a/b/c", root.to_str().unwrap()),
    ]);
    let added = get(&mut cache, MAX_AGE_MS + 1);
    assert!(added.0.contains(&text(&cloned)), "{added:?}");
    assert!(!added.1.contains(&text(&quiet)), "{added:?}");
    assert_eq!(
        get(&mut cache, MAX_AGE_MS + 1),
        added,
        "written to the file"
    );

    // A new process sweeps the folders: a repository made while nothing listened is found.
    fs::create_dir_all(root.join("later/.git")).unwrap();
    let swept = get(&mut FindCache::new(base.join(FOUND_FILE)), MAX_AGE_MS + 2);
    assert!(swept.0.contains(&text(&root.join("later"))), "{swept:?}");
    // A file cut short is not used: the folders are looked for again.
    fs::write(base.join(FOUND_FILE), "R\t/cut\n").unwrap();
    assert_eq!(get(&mut cache, MAX_AGE_MS + 2), swept);
    fs::remove_dir_all(&base).unwrap();
}
