//! The plain-copy finder holds no list of the plain folders (OSS-6988): a home folder holds a hundred thousand of them, and
//! the list of their paths was most of the first walk's peak. The finder reads each folder as the walk meets it and holds
//! one group of copies. A counting allocator takes the most bytes live at once while the finder runs. This is a count of
//! requested bytes, not a Mac footprint.

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use swarmjanitor::find::{find_found, find_plain, plain_copies_in, plain_copies_walked};

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Count;

fn grow(n: usize) {
    let now = LIVE.fetch_add(n, Ordering::Relaxed) + n;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

// SAFETY: every method passes its arguments straight to the system allocator, which this trait is meant to wrap; the
// counters only add and subtract the requested sizes.
unsafe impl GlobalAlloc for Count {
    // SAFETY: the layout and pointer are the caller's, passed on unchanged.
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        grow(l.size());
        System.alloc(l)
    }
    // SAFETY: the layout and pointer are the caller's, passed on unchanged.
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Ordering::Relaxed);
        System.dealloc(p, l)
    }
    // SAFETY: the layout and pointer are the caller's, passed on unchanged.
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        LIVE.fetch_sub(l.size(), Ordering::Relaxed);
        grow(n);
        System.realloc(p, l, n)
    }
}

#[global_allocator]
static A: Count = Count;

#[test]
fn the_finder_holds_one_group_of_copies_and_never_the_list_of_plain_folders() {
    let root = std::env::temp_dir().join(format!("sj-plain-heap-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("repo/.git")).unwrap();
    fs::write(root.join("repo/a.txt"), "").unwrap();
    let many = 20_000;
    for i in 0..many {
        let d = root.join(format!("g{:02}/plain-folder-{i:05}", i % 50));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join(if i % 1000 == 7 { "a.txt" } else { "b.txt" }), "").unwrap();
    }
    let r = root.to_str().unwrap().to_string();
    let roots = std::slice::from_ref(&r);
    let found = find_found(roots);
    let mut top = |_: &str| Some(vec!["a.txt".to_string()]);
    let want = plain_copies_in(&find_plain(roots), &found, &mut top);
    assert_eq!(want.len(), 20, "{} copies", want.len());
    let base = LIVE.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let got = plain_copies_walked(roots, &found, &mut top);
    let held = PEAK.load(Ordering::Relaxed) - base;
    assert_eq!(got, want);
    // The list of 20,000 paths alone is over 1.5 MB; one group of 512 copies is a small part of that.
    assert!(
        held < 700_000,
        "the finder held {held} bytes at its highest over {many} plain folders"
    );
    let _ = fs::remove_dir_all(&root);
}
