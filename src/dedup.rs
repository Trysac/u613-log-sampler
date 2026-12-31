//! Collapsing of repeated messages inside a time window.

use std::collections::HashMap;
use std::fmt;

use crate::failure::SamplerError;
use crate::metrics::Stats;
use crate::records::Record;
use crate::rng::{hash_bytes, u64_to_f64};
use crate::templating::Template;

const MAX_SAMPLE_BYTES: usize = 1_024;
const MAX_TEMPLATES: usize = 1_000_000;

/// The line that stands for a run of repeated messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    /// The first message of the run (cut at 1024 bytes).
    pub message: String,
    /// How many later lines were collapsed.
    pub repeated: u64,
    /// Time of the first line, in milliseconds.
    pub first_ms: u64,
    /// Time of the last collapsed line, in milliseconds.
    pub last_ms: u64,
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} repeated={} first={} last={}",
            self.message, self.repeated, self.first_ms, self.last_ms
        )
    }
}

/// What the deduplicator emits.
#[derive(Debug, Clone, PartialEq)]
pub enum Emission {
    /// A line to print as it is.
    Line(Record),
    /// A summary of collapsed repeats.
    Summary(Summary),
}

#[derive(Debug, Clone)]
struct Group {
    start: u64,
    last: u64,
    repeated: u64,
    sample: String,
}

impl Group {
    fn summary(&self) -> Option<Summary> {
        (self.repeated > 0).then(|| Summary {
            message: self.sample.clone(),
            repeated: self.repeated,
            first_ms: self.start,
            last_ms: self.last,
        })
    }
}

fn clip_bytes(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

fn template_id(template: &str) -> u128 {
    let high = hash_bytes(0x1234, template.as_bytes());
    let low = hash_bytes(0x9876, template.as_bytes());
    (u128::from(high) << 64) | u128::from(low)
}

fn summaries_sorted(groups: HashMap<u128, Group>) -> Vec<Emission> {
    let mut list: Vec<(u128, Group)> = groups.into_iter().collect();
    list.sort_by_key(|(id, group)| (group.start, *id));
    list.into_iter()
        .filter_map(|(_, group)| group.summary())
        .map(Emission::Summary)
        .collect()
}

/// Replaces messages with the same template inside a time window by the first line and one
/// summary line (`repeated=N first=.. last=..`).
///
/// Time is passed in by the caller (milliseconds), so behaviour is deterministic. Summaries
/// are emitted when a window ends on the next equal line, when the tracked-template limit
/// forces the older generation out, or on [`Deduplicator::flush`].
#[derive(Debug, Clone)]
pub struct Deduplicator {
    window_ms: u64,
    half: usize,
    keep_errors: bool,
    current: HashMap<u128, Group>,
    previous: HashMap<u128, Group>,
    stats: Stats,
}

impl Deduplicator {
    /// Creates a deduplicator with a window in milliseconds and a limit of tracked templates.
    ///
    /// # Errors
    ///
    /// [`SamplerError::InvalidConfig`] when `window_ms` is 0 or `max_templates` is outside
    /// 2..=1000000.
    pub fn new(window_ms: u64, max_templates: usize) -> Result<Self, SamplerError> {
        if window_ms == 0 {
            return Err(SamplerError::config("window must be at least 1 ms"));
        }
        if !(2..=MAX_TEMPLATES).contains(&max_templates) {
            return Err(SamplerError::config(
                "max_templates must be between 2 and 1000000",
            ));
        }
        Ok(Self {
            window_ms,
            half: max_templates / 2,
            keep_errors: true,
            current: HashMap::new(),
            previous: HashMap::new(),
            stats: Stats::default(),
        })
    }

    /// Whether lines at `error` level or higher always pass untouched (default `true`).
    #[must_use]
    pub fn keep_errors(mut self, keep: bool) -> Self {
        self.keep_errors = keep;
        self
    }

    fn emit_line(&mut self, record: &Record, out: &mut Vec<Emission>) {
        self.stats.kept += 1;
        let mut line = record.clone();
        line.sample_weight = 1.0;
        out.push(Emission::Line(line));
    }

    fn insert(&mut self, id: u128, group: Group, out: &mut Vec<Emission>) {
        if self.current.len() >= self.half {
            let old = std::mem::take(&mut self.previous);
            out.extend(summaries_sorted(old));
            self.previous = std::mem::take(&mut self.current);
        }
        self.current.insert(id, group);
    }

    /// Offers a record seen at `now_ms` and returns what to emit now.
    ///
    /// # Errors
    ///
    /// [`SamplerError::InputTooLarge`] when the message is longer than 65536 bytes.
    pub fn offer(&mut self, now_ms: u64, record: &Record) -> Result<Vec<Emission>, SamplerError> {
        let mut out = Vec::new();
        self.stats.seen += 1;
        if self.keep_errors && record.level.is_error() {
            self.emit_line(record, &mut out);
            return Ok(out);
        }
        let id = template_id(Template::of(&record.message)?.as_str());
        let existing = self
            .current
            .remove(&id)
            .or_else(|| self.previous.remove(&id));
        let group = match existing {
            Some(mut group) if now_ms.saturating_sub(group.start) < self.window_ms => {
                group.repeated += 1;
                group.last = group.last.max(now_ms);
                self.stats.dropped += 1;
                group
            }
            stale => {
                if let Some(old) = &stale {
                    out.extend(old.summary().map(Emission::Summary));
                }
                self.emit_line(record, &mut out);
                Group {
                    start: now_ms,
                    last: now_ms,
                    repeated: 0,
                    sample: clip_bytes(&record.message, MAX_SAMPLE_BYTES),
                }
            }
        };
        self.insert(id, group, &mut out);
        Ok(out)
    }

    /// Emits the summaries of every pending group and forgets them. Call it at the end of the
    /// stream so no count is lost.
    pub fn flush(&mut self) -> Vec<Emission> {
        let mut all = std::mem::take(&mut self.previous);
        all.extend(std::mem::take(&mut self.current));
        summaries_sorted(all)
    }

    /// Totals so far: `kept` counts emitted lines, `dropped` counts collapsed ones.
    #[must_use]
    pub fn stats(&self) -> Stats {
        Stats {
            tracked: self.current.len() + self.previous.len(),
            weight_sum: u64_to_f64(self.stats.seen),
            ..self.stats
        }
    }
}
