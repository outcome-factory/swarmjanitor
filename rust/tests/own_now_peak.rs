//! The last look before the removals of a walk stays within its share of the 5 MB bar (docs/rust.md). The shape is the dev
//! Mac's, read on 2027-01-01: a user temp folder of 41,000 entries, about 1,000 old folders in it that each hold a copy of
//! a known repository (each is refused at the last look, every walk), 21,000 known repositories of which about 3,000 have a
//! remote branch, and a few dozen linked worktrees. The look asks each folder with the folders around it and the tree inside
//! it, as the walk does, and its own highest footprint must stay within the share. A Mac footprint: the `mac` job of CI.
#![cfg(target_os = "macos")]

use std::fs;
use swarmjanitor::fullpass::{Own, PassPeak};
use swarmjanitor::ownnow::{OwnNow, Places};

const MB: f64 = 1024.0 * 1024.0;
/// What the last look may add to the footprint a walk holds before it, at its highest.
const SHARE_BYTES: f64 = 1.6 * MB;
const TEMP_ENTRIES: usize = 40_000;
const COPIES: usize = 1_000;
const REPOS: usize = 21_000;
const WITH_BRANCH: usize = 3_000;

#[test]
fn the_last_look_before_1000_removals_in_a_temp_folder_of_41000_entries_adds_under_its_share() {
    let base = fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("sj-own-peak-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let (home, temp) = (base.join("home"), base.join("temp"));
    fs::create_dir_all(&temp).unwrap();
    for n in 0..REPOS {
        fs::create_dir_all(home.join(format!("group-{:03}/repo-{n:06}/.git", n % 300))).unwrap();
    }
    for n in 0..TEMP_ENTRIES {
        fs::create_dir(temp.join(format!("young-{n:06}"))).unwrap();
    }
    for n in 0..COPIES {
        // A folder holding a folder that holds the top-level name of the first repository that has a branch.
        let inner = temp.join(format!("oss-test-copy-{n:05}/inner"));
        fs::create_dir_all(&inner).unwrap();
        fs::write(inner.join("top-0.txt"), "x").unwrap();
    }
    let with = |repo: &str| {
        let n: usize = repo.rsplit('-').next()?.parse().ok()?;
        n.is_multiple_of(REPOS / WITH_BRANCH)
            .then(|| vec![format!("top-{}.txt", n / (REPOS / WITH_BRANCH))])
    };
    let (roots, temp_root) = (
        vec![home.to_str().unwrap().to_string()],
        temp.to_str().unwrap().to_string(),
    );
    let mut own = OwnNow::new(Places {
        roots: &roots,
        scratch_root: None,
        temp_roots: vec![&temp_root],
        boards: Vec::new(),
    });
    let mut top = |repo: &str| with(repo);
    swarmjanitor::give_back_memory();
    let before = footprint_now();
    let mut peak = PassPeak(Own);
    peak.begin();
    let mut refused = 0;
    for n in 0..COPIES {
        let path = format!("{temp_root}/oss-test-copy-{n:05}");
        if own
            .keeps(&path, Some("no-rule-folder"), Some(&mut top))
            .is_some()
        {
            refused += 1;
        }
    }
    let at_most = peak.end() as f64;
    assert_eq!(refused, COPIES, "each folder holds a copy of a repository");
    println!("last-look-peak {:.2} MB", at_most / MB);
    assert!(
        at_most <= before + SHARE_BYTES,
        "the last look peaked at {:.2} MB, over its share of {:.1} MB above the {:.2} MB held before it",
        at_most / MB,
        SHARE_BYTES / MB,
        before / MB
    );
    let _ = fs::remove_dir_all(&base);
}

/// The footprint of this process now, in bytes.
fn footprint_now() -> f64 {
    swarmjanitor::footprint_bytes().map_or(0.0, |(now, _)| now as f64)
}
