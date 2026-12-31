//! Samplers that decide line by line: by hashed key and by count per key.

use std::collections::HashMap;

use crate::failure::SamplerError;
use crate::metrics::Stats;
use crate::records::{MAX_KEY_BYTES, Record};
use crate::rng::{hash_bytes, mix, u64_to_f64};

const MAX_TRACKED_KEYS: usize = 10_000_000;
const DEFAULT_MAX_KEYS: usize = 10_000;

fn tally(stats: &mut Stats, outcome: Option<f64>) {
    stats.seen += 1;
    match outcome {
        Some(weight) => {
            stats.kept += 1;
            stats.weight_sum += weight;
        }
        None => stats.dropped += 1,
    }
}

/// Keeps a fixed fraction of keys. The decision is a hash of the key and the seed, so every
/// line with the same key (for example a `trace_id`) is kept or dropped together.
#[derive(Debug, Clone)]
pub struct RateSampler {
    rate: f64,
    seed: u64,
    keep_errors: bool,
    stats: Stats,
}

impl RateSampler {
    /// Creates a sampler that keeps about `rate` of the keys.
    ///
    /// # Errors
    ///
    /// [`SamplerError::InvalidConfig`] when `rate` is not between 0 and 1.
    pub fn new(rate: f64, seed: u64) -> Result<Self, SamplerError> {
        if !(0.0..=1.0).contains(&rate) {
            return Err(SamplerError::config("rate must be between 0 and 1"));
        }
        Ok(Self {
            rate,
            seed,
            keep_errors: true,
            stats: Stats::default(),
        })
    }

    /// Whether lines at `error` level or higher always pass (default `true`).
    #[must_use]
    pub fn keep_errors(mut self, keep: bool) -> Self {
        self.keep_errors = keep;
        self
    }

    /// The configured rate.
    #[must_use]
    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// Pure decision for a key: the same key always gives the same answer.
    #[must_use]
    pub fn keeps(&self, key: &str) -> bool {
        self.decide(hash_bytes(self.seed, key.as_bytes()))
    }

    fn decide(&self, hash: u64) -> bool {
        u64_to_f64(hash >> 11) / 9_007_199_254_740_992.0 < self.rate
    }

    /// Offers a record. Returns its sample weight when kept: `1 / rate`, or 1 for an error
    /// that passes. A record without a key is decided by its position in the stream.
    pub fn offer(&mut self, record: &Record) -> Option<f64> {
        let outcome = if self.keep_errors && record.level.is_error() {
            Some(1.0)
        } else {
            let keep = match &record.key {
                Some(key) => self.keeps(key),
                None => self.decide(mix(self.seed ^ self.stats.seen)),
            };
            if keep { Some(1.0 / self.rate) } else { None }
        };
        tally(&mut self.stats, outcome);
        outcome
    }

    /// Totals so far.
    #[must_use]
    pub fn stats(&self) -> Stats {
        self.stats
    }
}

#[derive(Debug, Clone)]
struct KeyTable {
    current: HashMap<String, u64>,
    previous: HashMap<String, u64>,
    half: usize,
}

impl KeyTable {
    fn new(max_keys: usize) -> Self {
        Self {
            current: HashMap::new(),
            previous: HashMap::new(),
            half: max_keys / 2,
        }
    }

    /// Returns how many times the key was seen before and counts this one. Two generations
    /// keep the table under `max_keys`; the older generation is forgotten when the newer is full.
    fn bump(&mut self, key: &str) -> u64 {
        if let Some(count) = self.current.get_mut(key) {
            let before = *count;
            *count = before.saturating_add(1);
            return before;
        }
        let before = self.previous.remove(key).unwrap_or(0);
        if self.current.len() >= self.half {
            self.previous = std::mem::take(&mut self.current);
        }
        self.current
            .insert(key.to_owned(), before.saturating_add(1));
        before
    }

    fn len(&self) -> usize {
        self.current.len() + self.previous.len()
    }
}

/// Keeps the first `first` lines of each key, then one line of each `then_every`.
///
/// The number of tracked keys is limited; when the limit is reached the least recently
/// started generation of keys is forgotten, so a forgotten key starts again from its first lines.
#[derive(Debug, Clone)]
pub struct PerKeySampler {
    first: u64,
    then_every: u64,
    max_keys: usize,
    keep_errors: bool,
    table: KeyTable,
    stats: Stats,
}

impl PerKeySampler {
    /// Creates a sampler tracking up to 10000 keys.
    ///
    /// # Errors
    ///
    /// [`SamplerError::InvalidConfig`] when `then_every` is 0.
    pub fn new(first: u64, then_every: u64) -> Result<Self, SamplerError> {
        if then_every == 0 {
            return Err(SamplerError::config("then_every must be at least 1"));
        }
        Ok(Self {
            first,
            then_every,
            max_keys: DEFAULT_MAX_KEYS,
            keep_errors: true,
            table: KeyTable::new(DEFAULT_MAX_KEYS),
            stats: Stats::default(),
        })
    }

    /// Sets the limit of tracked keys and forgets the current ones.
    ///
    /// # Errors
    ///
    /// [`SamplerError::InvalidConfig`] when `max_keys` is below 2 or above 10000000.
    pub fn max_keys(mut self, max_keys: usize) -> Result<Self, SamplerError> {
        if !(2..=MAX_TRACKED_KEYS).contains(&max_keys) {
            return Err(SamplerError::config(
                "max_keys must be between 2 and 10000000",
            ));
        }
        self.max_keys = max_keys;
        self.table = KeyTable::new(max_keys);
        Ok(self)
    }

    /// Whether lines at `error` level or higher always pass (default `true`).
    #[must_use]
    pub fn keep_errors(mut self, keep: bool) -> Self {
        self.keep_errors = keep;
        self
    }

    /// Offers a line of a key. Returns its sample weight when kept: 1 for the first lines,
    /// `then_every` afterwards.
    ///
    /// # Errors
    ///
    /// [`SamplerError::InputTooLarge`] when the key is longer than 1024 bytes.
    pub fn offer_key(&mut self, key: &str) -> Result<Option<f64>, SamplerError> {
        if key.len() > MAX_KEY_BYTES {
            return Err(SamplerError::InputTooLarge {
                limit: MAX_KEY_BYTES,
            });
        }
        let count = self.table.bump(key);
        let outcome = if count < self.first {
            Some(1.0)
        } else if (count - self.first) % self.then_every == self.then_every - 1 {
            Some(u64_to_f64(self.then_every))
        } else {
            None
        };
        tally(&mut self.stats, outcome);
        Ok(outcome)
    }

    /// Offers a record, using its key (records without a key share one bucket).
    ///
    /// # Errors
    ///
    /// [`SamplerError::InputTooLarge`] when the key is longer than 1024 bytes.
    pub fn offer(&mut self, record: &Record) -> Result<Option<f64>, SamplerError> {
        if self.keep_errors && record.level.is_error() {
            tally(&mut self.stats, Some(1.0));
            return Ok(Some(1.0));
        }
        self.offer_key(record.key.as_deref().unwrap_or(""))
    }

    /// Totals so far; `tracked` never exceeds the configured limit.
    #[must_use]
    pub fn stats(&self) -> Stats {
        Stats {
            tracked: self.table.len(),
            ..self.stats
        }
    }
}
