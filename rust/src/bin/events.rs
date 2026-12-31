//! Trial: learn which folders changed from the macOS file event stream, with no walk and no stat of every folder.
//!
//! events watch <root> <seconds> [since]   listen for that long, then print counts, CPU and peak memory;
//!                                          [since] is an event id kept from an earlier run (replays what was missed)
//! events touch <root> <count>              add a file to <count> folders of the tree (run in another process, so
//!                                          the writer's CPU is not counted as the watcher's)
//!
//! Use the tree that `walk gen <root> <folders>` makes.
#[cfg(target_os = "macos")]
mod imp {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::Duration;
    use swarmjanitor::sys::fsevents::{Stream, MUST_SCAN_SUB_DIRS, SINCE_NOW};

    const LATENCY_SECONDS: f64 = 1.0;

    #[derive(Default)]
    struct Counts {
        events: AtomicU64,
        batches: AtomicU64,
        rescans: AtomicU64,
    }

    fn watch(root: &Path, seconds: u64, since: u64) {
        let counts = Arc::new(Counts::default());
        let c = Arc::clone(&counts);
        let c0 = swarmjanitor::cpu_ms();
        let stream = Stream::start(
            root.to_str().unwrap(),
            since,
            LATENCY_SECONDS,
            false,
            Box::new(move |evs| {
                c.events.fetch_add(evs.len() as u64, Ordering::Relaxed);
                c.batches.fetch_add(1, Ordering::Relaxed);
                let r = evs
                    .iter()
                    .filter(|e| e.flags & MUST_SCAN_SUB_DIRS != 0)
                    .count();
                c.rescans.fetch_add(r as u64, Ordering::Relaxed);
            }),
        )
        .expect("the stream starts");
        std::thread::sleep(Duration::from_secs(seconds));
        println!(
            "watched {seconds} s: {} events in {} batches, {} rescans asked, last event id {}, cpu {:.1} ms, peak rss {:.2} MB",
            counts.events.load(Ordering::Relaxed),
            counts.batches.load(Ordering::Relaxed),
            counts.rescans.load(Ordering::Relaxed),
            stream.latest_id(),
            swarmjanitor::cpu_ms() - c0,
            swarmjanitor::peak_rss_bytes() as f64 / 1048576.0
        );
    }

    /// Folders of the tree, deepest levels first reached by a plain walk; only used by the writer.
    fn folders(root: &Path, want: usize) -> Vec<PathBuf> {
        let mut out = vec![root.to_path_buf()];
        let mut i = 0;
        while i < out.len() && out.len() < want {
            if let Ok(rd) = fs::read_dir(&out[i]) {
                for e in rd.flatten() {
                    if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        out.push(e.path());
                    }
                }
            }
            i += 1;
        }
        out
    }

    fn touch(root: &Path, count: usize) {
        let all = folders(root, 40_000);
        let n = all.len();
        for i in 0..count {
            let _ = fs::write(all[(i * 997 + 13) % n].join("e.txt"), format!("{i}"));
        }
        println!("touched {count} of {n} folders");
    }

    pub fn run() {
        let a: Vec<String> = std::env::args().collect();
        match a.get(1).map(String::as_str) {
            Some("watch") => watch(
                Path::new(&a[2]),
                a[3].parse().unwrap(),
                a.get(4).map(|s| s.parse().unwrap()).unwrap_or(SINCE_NOW),
            ),
            Some("touch") => touch(Path::new(&a[2]), a[3].parse().unwrap()),
            _ => {
                eprintln!(
                    "usage: events watch <root> <seconds> [since] | events touch <root> <count>"
                )
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn main() {
    imp::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("events reads the Mac file event stream and runs on macOS only");
    std::process::exit(2);
}
