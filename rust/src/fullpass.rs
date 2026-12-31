//! The `full-pass` line of `results.jsonl`: each full walk of the Rust engine adds one line to the file the Node
//! engine's checks share (`docs/telemetry.md`). The file is append only; the Node engine prunes it (60 days).
//!
//! `{"at","check":"full-pass","engine":"rust","mb","cpuMs","cpuShare","first"}`, and `"fault":true` for a pass that
//! failed. `mb` is the peak footprint in MB, `cpuMs` the processor time of the pass, `cpuShare` that time over the
//! fixed mean `cpuMs` of the Node engine's whole passes, 29,651 ms (`NODE_MEAN_CPU_MS`),
//! and `first` is true for the first pass after a start.

use crate::log::{iso, json_string};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// The file in the settings folder.
pub const FILE: &str = "results.jsonl";
/// How much of the end of the file is read to find the Node engine's last full-pass line.
const TAIL_BYTES: u64 = 256 * 1024;

/// What one pass read about itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pass {
    pub peak_bytes: u64,
    pub cpu_ms: f64,
    pub first: bool,
    pub fault: bool,
}

/// The mean processor time of the 63 whole passes of the Node engine kept from before the switch, in ms: the fixed base of
/// `cpuShare`. The one-hundredth bar is a hundredth of it.
pub const NODE_MEAN_CPU_MS: f64 = 29_651.0;

/// The line for `pass` at `at_ms`, with its newline.
pub fn render(at_ms: i64, pass: &Pass) -> String {
    let mut out = String::from("{\"at\":");
    json_string(&iso(at_ms), &mut out);
    out.push_str(",\"check\":\"full-pass\",\"engine\":\"rust\"");
    out.push_str(&format!(
        ",\"mb\":{:.3},\"cpuMs\":{:.1}",
        pass.peak_bytes as f64 / 1_048_576.0,
        pass.cpu_ms
    ));
    out.push_str(&format!(
        ",\"cpuShare\":{:.4}",
        pass.cpu_ms / NODE_MEAN_CPU_MS
    ));
    out.push_str(&format!(",\"first\":{}", pass.first));
    if pass.fault {
        out.push_str(",\"fault\":true");
    }
    out.push_str("}\n");
    out
}

/// The end of `file` as text (a cut first line is dropped by the line scan). Empty when it cannot be read.
pub(crate) fn tail(file: &Path) -> String {
    let Ok(mut f) = std::fs::File::open(file) else {
        return String::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if f.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)))
        .is_err()
    {
        return String::new();
    }
    let mut buf = Vec::new();
    let _ = f.take(TAIL_BYTES).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

/// Appends the line of `pass` to `results.jsonl` in `dir`. A line that cannot be written is lost, never an error.
pub fn append(dir: &Path, at_ms: i64, pass: &Pass) {
    let line = render(at_ms, pass);
    append_line(dir, &line);
}

/// Appends one finished line (newline included) to `results.jsonl` in `dir`: the one writer of the file for every
/// check the Rust engine writes. A line that cannot be written is lost, never an error.
pub fn append_line(dir: &Path, line: &str) {
    let file = dir.join(FILE);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&file)
    {
        let _ = f.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASS: Pass = Pass {
        peak_bytes: 2_621_440,
        cpu_ms: 50.0,
        first: true,
        fault: false,
    };

    #[test]
    fn the_line_holds_every_field_the_ticket_names() {
        let t = render(
            0,
            &Pass {
                cpu_ms: 296.51,
                ..PASS
            },
        );
        assert_eq!(
            t,
            "{\"at\":\"1970-01-01T00:00:00.000Z\",\"check\":\"full-pass\",\"engine\":\"rust\",\"mb\":2.500,\"cpuMs\":296.5,\"cpuShare\":0.0100,\"first\":true}\n"
        );
    }

    #[test]
    fn the_share_reads_the_fixed_base_and_a_fault_is_marked() {
        let t = render(
            0,
            &Pass {
                cpu_ms: 29_651.0,
                fault: true,
                first: false,
                ..PASS
            },
        );
        assert!(t.contains("\"cpuShare\":1.0000"), "{t}");
        assert!(t.contains("\"first\":false,\"fault\":true}"), "{t}");
    }

    #[test]
    fn append_adds_one_line_for_each_pass() {
        let dir = std::env::temp_dir().join(format!("sj-fullpass-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _ = std::fs::remove_dir_all(dir.join(FILE));
        std::fs::write(dir.join(FILE), "{\"check\":\"other\"}\n").unwrap();
        append(&dir, 0, &PASS);
        append(
            &dir,
            1000,
            &Pass {
                first: false,
                ..PASS
            },
        );
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[1].contains("\"cpuShare\":0.0017,\"first\":true"));
        assert!(lines[2].contains("\"first\":false"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
