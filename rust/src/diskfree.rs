//! The hourly `disk-stays-free` line of `results.jsonl`, written by the Rust engine through `fullpass::append_line`:
//! `{"at","check":"disk-stays-free","ok"}`. The engine reads the free share of the data volume from macOS each turn
//! and keeps the highest share seen in the hour. The line says `ok` false only when the whole hour stayed under 10
//! percent free. The hour is read from the last line of the check in the file, so a restart skips and doubles no
//! hour. It only reads the volume; it never writes to it.

use crate::fullpass::{append_line, tail, FILE};
use crate::log::{iso, json_string};
use std::path::Path;

/// The gap between two lines.
pub const EVERY_MS: i64 = 60 * 60_000;
/// The share of the volume that must stay free.
pub const MIN_SHARE: f64 = 0.10;

/// The `at` of the last line of the check.
pub fn last_at(text: &str) -> Option<i64> {
    text.lines()
        .rev()
        .find(|l| l.contains("\"check\":\"disk-stays-free\""))
        .and_then(|l| {
            let rest = &l[l.find("\"at\":\"")? + 6..];
            crate::cli::parse_iso(&rest[..rest.find('"')?])
        })
}

/// The line for one hour, with its newline.
pub fn render(at_ms: i64, ok: bool) -> String {
    let mut out = String::from("{\"at\":");
    json_string(&iso(at_ms), &mut out);
    out.push_str(&format!(",\"check\":\"disk-stays-free\",\"ok\":{ok}}}\n"));
    out
}

/// The highest free share seen since the last line.
#[derive(Default)]
pub struct Watch {
    best: Option<f64>,
}

impl Watch {
    /// Takes one reading of the free share (0 to 1); `None` when the volume cannot be read.
    pub fn see(&mut self, share: Option<f64>) {
        if let Some(s) = share {
            self.best = Some(self.best.map_or(s, |b| b.max(s)));
        }
    }

    /// Writes one line when an hour has passed since the last line and the hour has a reading. Gives the line written.
    pub fn check(&mut self, dir: &Path, now: i64) -> Option<String> {
        if last_at(&tail(&dir.join(FILE))).is_some_and(|l| (0..EVERY_MS).contains(&(now - l))) {
            return None;
        }
        let best = self.best.take()?;
        let line = render(now, best >= MIN_SHARE);
        append_line(dir, &line);
        Some(line)
    }
}

/// The free share of the data volume as macOS reports it; `None` when it cannot be read.
pub fn read_share() -> Option<f64> {
    crate::sys::free_share()
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_798_156_800_000;

    fn temp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sj-df-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn an_hour_under_ten_percent_records_ok_false() {
        let d = temp("low");
        let mut w = Watch::default();
        w.see(Some(0.04));
        w.see(Some(0.07));
        let line = w.check(&d, T0).unwrap();
        assert!(line.ends_with("\"check\":\"disk-stays-free\",\"ok\":false}\n"));
        assert_eq!(std::fs::read_to_string(d.join(FILE)).unwrap(), line);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_hour_with_room_records_ok_true_and_one_dip_does_not_fail_it() {
        let d = temp("ok");
        let mut w = Watch::default();
        w.see(Some(0.03));
        w.see(Some(0.40));
        assert!(w.check(&d, T0).unwrap().contains("\"ok\":true"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn one_line_each_hour_kept_across_a_restart_and_none_without_a_reading() {
        let d = temp("hour");
        let mut w = Watch::default();
        assert!(w.check(&d, T0).is_none());
        w.see(Some(0.5));
        assert!(w.check(&d, T0).is_some());
        let mut again = Watch::default();
        again.see(Some(0.5));
        assert!(again.check(&d, T0 + EVERY_MS - 1).is_none());
        again.see(Some(0.5));
        assert!(again.check(&d, T0 + EVERY_MS).is_some());
        assert_eq!(
            std::fs::read_to_string(d.join(FILE))
                .unwrap()
                .lines()
                .count(),
            2
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_small_test_volume_reads_a_share_between_zero_and_one() {
        let s = read_share().unwrap();
        assert!(s > 0.0 && s <= 1.0);
    }
}
