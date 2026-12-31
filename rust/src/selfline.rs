//! The engine's own `self` line, once a minute: how much memory it holds (`rssMb`, the physical footprint), its
//! highest so far (`peakMb`) and the share of one core it used since the last line (`cpuPct`). The app's
//! scorecard reads these lines for its memory-used and processor-used numbers, as it does for the Node engine.
use crate::log::Obj;

/// How often the line is written.
pub const EVERY_MS: i64 = 60_000;

#[derive(Default)]
pub struct SelfClock {
    last_at: Option<i64>,
    last_cpu_ms: f64,
}

impl SelfClock {
    /// Whether the next `due` call may give a line (the caller reads the process only then).
    pub fn wants(&self, now_ms: i64) -> bool {
        self.last_at.is_none_or(|l| now_ms - l >= EVERY_MS)
    }

    /// The line's fields when one is due at `now_ms`, else `None`. The first call only starts the clock.
    pub fn due(&mut self, now_ms: i64, footprint: u64, peak: u64, cpu_ms: f64) -> Option<String> {
        let Some(last) = self.last_at else {
            self.last_at = Some(now_ms);
            self.last_cpu_ms = cpu_ms;
            return None;
        };
        let gap = now_ms - last;
        if gap < EVERY_MS {
            return None;
        }
        let cpu_pct = (cpu_ms - self.last_cpu_ms) / gap as f64 * 100.0;
        self.last_at = Some(now_ms);
        self.last_cpu_ms = cpu_ms;
        Some(line(footprint, peak, cpu_pct))
    }
}

fn mb(bytes: u64) -> f64 {
    (bytes as f64 / 1_048_576.0 * 100.0).round() / 100.0
}

/// The `self` line body (no time; `Log::write_object` adds it).
pub fn line(footprint: u64, peak: u64, cpu_pct: f64) -> String {
    let inner = Obj::new()
        .opt_num("rssMb", Some(mb(footprint)))
        .opt_num("peakMb", Some(mb(peak.max(footprint))))
        .opt_num("cpuPct", Some((cpu_pct * 100.0).round() / 100.0))
        .build();
    Obj::new().str("engine", "rust").raw("self", &inner).build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_call_starts_the_clock_and_a_minute_later_a_line_comes() {
        let mut c = SelfClock::default();
        assert_eq!(c.due(0, 1 << 20, 1 << 20, 0.0), None);
        assert_eq!(c.due(59_000, 1 << 20, 1 << 20, 10.0), None);
        let l = c.due(60_000, 3 << 20, 4 << 20, 600.0).unwrap();
        assert_eq!(
            l,
            r#"{"engine":"rust","self":{"rssMb":3,"peakMb":4,"cpuPct":1}}"#
        );
    }

    #[test]
    fn the_peak_never_sits_under_the_reading() {
        assert!(line(5 << 20, 1 << 20, 0.0).contains(r#""peakMb":5"#));
    }
}
