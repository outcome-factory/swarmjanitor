//! A turn reads the cache file without holding its first line (OSS-6988): on a home folder that line is megabytes of the
//! Node engine's own records, which this engine never reads, and holding it as text and as a tree was most of a turn's
//! peak. A counting allocator takes the most bytes live at once while the file is read for the candidates' verdicts and
//! while it is rewritten. This is a count of requested bytes, not a Mac footprint.

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::HashSet;
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use swarmjanitor::cachefile::{each_chunk, rewrite_keeping};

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

fn held_by<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let base = LIVE.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let out = f();
    (out, PEAK.load(Ordering::Relaxed).saturating_sub(base))
}

#[test]
fn a_cache_with_a_head_of_megabytes_is_read_and_rewritten_without_holding_the_head() {
    let dir = std::env::temp_dir().join(format!("sj-cache-head-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("cache.json");
    // A first line of about 4 MB: the records Node keeps, in thousands of members this engine does not read.
    let mut head = String::from("{\"format\":4,\"records\":{");
    for i in 0..30_000 {
        head.push_str(&format!(
            "\"/made/up/session/folder/{i:06}/record.json\":{{\"key\":\"k{i}\",\"paths\":[\"/made/up/path/{i:06}\"],\"ids\":[]}},"
        ));
    }
    head.push_str("\"last\":{}},\"roots\":{\"at\":1,\"list\":[]},\"keeps\":[]}");
    assert!(head.len() > 3_000_000, "{} bytes", head.len());
    let mut text = head;
    text.push_str("\n{\"/made/up\":{\"one\":1,\"two\":2,\"three\":3}}\n");
    fs::write(&file, text).unwrap();

    let mut seen = 0;
    let (_, read) =
        held_by(|| each_chunk(&file, |chunk| seen += chunk.len()).expect("a format 4 file"));
    assert_eq!(seen, 3);
    assert!(
        read < 300_000,
        "reading the verdicts held {read} bytes at its highest over a 3 MB first line"
    );

    let found: HashSet<String> = ["/made/up/one".to_string(), "/made/up/two".to_string()].into();
    let (done, rewrite) = held_by(|| rewrite_keeping(&file, &found).expect("a rewrite"));
    assert_eq!((done.kept, done.dropped), (2, 1));
    assert!(
        rewrite < 300_000,
        "rewriting the file held {rewrite} bytes at its highest over a 3 MB first line"
    );
    // The first line is copied as it was, and the verdicts kept follow it.
    let back = fs::read_to_string(&file).unwrap();
    assert!(back
        .starts_with("{\"format\":4,\"records\":{\"/made/up/session/folder/000000/record.json\""));
    assert!(
        back.contains("\"one\":1") && back.contains("\"two\":2") && !back.contains("\"three\"")
    );
    let _ = fs::remove_dir_all(&dir);
}
