#![doc = include_str!("../README.md")]
#![warn(missing_docs)]

pub mod cli;
mod dedup;
mod failure;
mod metrics;
mod records;
mod rng;
mod samplers;
mod templating;
mod uniform;

pub use dedup::{Deduplicator, Emission, Summary};
pub use failure::SamplerError;
pub use metrics::Stats;
pub use records::{Format, Level, Record, parse_timestamp_ms};
pub use samplers::{PerKeySampler, RateSampler};
pub use templating::Template;
pub use uniform::Reservoir;
