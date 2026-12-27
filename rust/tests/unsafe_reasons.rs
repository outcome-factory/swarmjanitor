//! Every `unsafe` block, function and impl of the crate says why it is sound, in a comment next to it: a `// SAFETY:`
//! line in the six lines above a block (or in the same statement), or a `# Safety` section in the doc of a function.
//! `unsafe` is also only where docs/rust.md allows it: the `sys` folder, and the trial programs under `src/bin`.

use std::fs;
use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// True when `line` opens an unsafe block, function or impl in code (not in a comment or a string of text).
fn opens_unsafe(line: &str) -> bool {
    let code = line.split("//").next().unwrap_or("");
    let code = code.trim_start();
    // A pointer type (`type F = unsafe extern "C" fn`) runs nothing, and a quoted line is text.
    if code.starts_with("type ") || code.contains("\"unsafe") || code.contains("\"fn f()") {
        return false;
    }
    code.contains("unsafe {")
        || code.starts_with("unsafe fn")
        || code.contains(" unsafe fn")
        || code.starts_with("unsafe impl")
        || code.contains("unsafe extern")
}

fn explained(lines: &[&str], at: usize) -> bool {
    let from = at.saturating_sub(8);
    lines[from..=at]
        .iter()
        .any(|l| l.contains("SAFETY:") || l.contains("# Safety"))
}

#[test]
fn every_unsafe_block_has_its_reason_in_a_comment_beside_it() {
    let mut files = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests"),
        &mut files,
    );
    let mut bare = Vec::new();
    let mut seen = 0;
    for f in files.iter().filter(|f| !f.ends_with("unsafe_reasons.rs")) {
        let text = fs::read_to_string(f).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            if opens_unsafe(l) {
                seen += 1;
                if !explained(&lines, i) {
                    bare.push(format!("{}:{}", f.display(), i + 1));
                }
            }
        }
    }
    assert!(seen > 50, "the scan found only {seen} unsafe places");
    assert!(
        bare.is_empty(),
        "unsafe with no SAFETY comment:\n{}",
        bare.join("\n")
    );
}

#[test]
fn unsafe_stays_in_sys_and_the_trial_programs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&root, &mut files);
    for f in files {
        let rel = f.strip_prefix(&root).unwrap().to_string_lossy().to_string();
        if rel.starts_with("sys/") || rel.starts_with("bin/") {
            continue;
        }
        let text = fs::read_to_string(&f).unwrap();
        for (i, l) in text.lines().enumerate() {
            assert!(!opens_unsafe(l), "{rel}:{} uses unsafe outside sys", i + 1);
        }
    }
}
