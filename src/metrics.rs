//! Counters reported by every sampler.

use std::fmt;

/// Totals of a sampler: what it saw, kept and dropped, and how much state it holds.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Stats {
    /// Lines offered.
    pub seen: u64,
    /// Lines kept.
    pub kept: u64,
    /// Lines dropped.
    pub dropped: u64,
    /// Keys or templates currently tracked in memory.
    pub tracked: usize,
    /// Sum of the sample weights of the kept lines.
    pub weight_sum: f64,
}

impl fmt::Display for Stats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "seen={} kept={} dropped={} tracked={} weight_sum={:.3}",
            self.seen, self.kept, self.dropped, self.tracked, self.weight_sum
        )
    }
}
