//! How long until a change grows old enough, as the walks that find a recent change see it. A walk that meets a file
//! newer than its cutoff notes the gap; the index reads it after the question, to know when a time keep can lift.

use std::cell::Cell;

thread_local! {
    static SOONEST: Cell<Option<i64>> = const { Cell::new(None) };
}

/// A walk found something changed at `changed_ms`, newer than its cutoff `cutoff_ms`. The gap is how long it takes,
/// from the look's own time, for the cutoff to pass it (less when the cutoff is the last restart, which is only early).
pub fn note(changed_ms: i64, cutoff_ms: i64) {
    let gap = changed_ms.saturating_sub(cutoff_ms).max(0);
    SOONEST.with(|s| s.set(Some(s.get().map_or(gap, |g| g.min(gap)))));
}

/// The smallest gap noted since the last call.
pub fn take() -> Option<i64> {
    SOONEST.with(Cell::take)
}
