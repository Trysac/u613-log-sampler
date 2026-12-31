//! Reservoir sampling: a uniform sample of fixed size from a stream of unknown length.

use crate::failure::SamplerError;
use crate::metrics::Stats;
use crate::rng::{SplitMix64, len_u64, u64_to_f64};

const MAX_RESERVOIR_CAPACITY: usize = 1_000_000;

/// A uniform random sample of at most `capacity` items (algorithm R), reproducible from a seed.
#[derive(Debug, Clone)]
pub struct Reservoir<T> {
    capacity: usize,
    items: Vec<T>,
    seen: u64,
    rng: SplitMix64,
}

impl<T> Reservoir<T> {
    /// Creates an empty reservoir.
    ///
    /// # Errors
    ///
    /// [`SamplerError::InvalidConfig`] when `capacity` is 0 or above 1000000.
    pub fn new(capacity: usize, seed: u64) -> Result<Self, SamplerError> {
        if capacity == 0 || capacity > MAX_RESERVOIR_CAPACITY {
            return Err(SamplerError::config(
                "reservoir capacity must be between 1 and 1000000",
            ));
        }
        Ok(Self {
            capacity,
            items: Vec::new(),
            seen: 0,
            rng: SplitMix64::new(seed),
        })
    }

    /// Offers one item of the stream.
    pub fn offer(&mut self, item: T) {
        self.seen = self.seen.saturating_add(1);
        if self.items.len() < self.capacity {
            self.items.push(item);
            return;
        }
        let slot = self.rng.below(self.seen);
        let place = usize::try_from(slot)
            .ok()
            .and_then(|index| self.items.get_mut(index));
        if let Some(place) = place {
            *place = item;
        }
    }

    /// The items currently in the sample.
    #[must_use]
    pub fn items(&self) -> &[T] {
        &self.items
    }

    /// Consumes the reservoir and returns its items.
    #[must_use]
    pub fn into_items(self) -> Vec<T> {
        self.items
    }

    /// Number of items in the sample.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// True when nothing was offered yet.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Number of items offered so far.
    #[must_use]
    pub fn seen(&self) -> u64 {
        self.seen
    }

    /// Maximum number of items kept.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// How many input items each kept item stands for (`seen / len`); 0 when empty.
    /// The weights of all kept items add up to the number of items seen.
    #[must_use]
    pub fn weight(&self) -> f64 {
        if self.items.is_empty() {
            return 0.0;
        }
        u64_to_f64(self.seen) / u64_to_f64(len_u64(self.items.len()))
    }

    /// Totals of the reservoir.
    #[must_use]
    pub fn stats(&self) -> Stats {
        let kept = len_u64(self.items.len());
        Stats {
            seen: self.seen,
            kept,
            dropped: self.seen.saturating_sub(kept),
            tracked: self.items.len(),
            weight_sum: if kept > 0 { u64_to_f64(self.seen) } else { 0.0 },
        }
    }

    /// Merges two reservoirs into one that behaves as if it had seen both streams: each slot
    /// comes from a side with a probability proportional to the items that side has seen.
    ///
    /// # Errors
    ///
    /// [`SamplerError::InvalidConfig`] when the capacities differ.
    pub fn merge(mut a: Self, mut b: Self) -> Result<Self, SamplerError> {
        if a.capacity != b.capacity {
            return Err(SamplerError::config(
                "reservoirs must have the same capacity",
            ));
        }
        let mut rng = SplitMix64::new(a.rng.next_u64() ^ b.rng.next_u64().rotate_left(17));
        let seen = a.seen.saturating_add(b.seen);
        let (mut remaining_a, mut remaining_b) = (a.seen, b.seen);
        let mut items = Vec::new();
        while items.len() < a.capacity && !(a.items.is_empty() && b.items.is_empty()) {
            let from_a = if b.items.is_empty() {
                true
            } else if a.items.is_empty() {
                false
            } else {
                rng.below(remaining_a.saturating_add(remaining_b)) < remaining_a
            };
            if from_a {
                let index = pick(&mut rng, a.items.len());
                items.push(a.items.swap_remove(index));
                remaining_a = remaining_a.saturating_sub(1);
            } else {
                let index = pick(&mut rng, b.items.len());
                items.push(b.items.swap_remove(index));
                remaining_b = remaining_b.saturating_sub(1);
            }
        }
        Ok(Self {
            capacity: a.capacity,
            items,
            seen,
            rng,
        })
    }
}

fn pick(rng: &mut SplitMix64, len: usize) -> usize {
    usize::try_from(rng.below(len_u64(len))).unwrap_or(0)
}
