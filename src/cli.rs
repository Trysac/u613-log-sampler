//! Command-line front end, a thin layer over the library types.

use std::io::{BufRead, Read, Write};
use std::str::FromStr;

use crate::dedup::{Deduplicator, Emission};
use crate::failure::SamplerError;
use crate::metrics::Stats;
use crate::records::{Format, MAX_LINE_BYTES, Record};
use crate::rng::{len_u64, u64_to_f64};
use crate::samplers::{PerKeySampler, RateSampler};
use crate::uniform::Reservoir;

const MAX_PASSED_ERRORS: usize = 100_000;

const USAGE: &str = "usage: trysac-log-sampler --mode <reservoir|rate|per-key|dedup> [options]\n\noptions:\n  --size N            reservoir size (default 100)\n  --seed N            seed (default 0)\n  --rate F            rate mode: fraction of keys kept (default 0.01)\n  --first N           per-key mode: lines kept first per key (default 10)\n  --then-every N      per-key mode: then 1 of every N (default 100)\n  --max-keys N        per-key mode: tracked keys limit (default 10000)\n  --window-ms N       dedup mode: window in milliseconds (default 1000)\n  --max-templates N   dedup mode: tracked templates limit (default 10000)\n  --json              read JSON Lines\n  --message-field F   JSON field of the message (default message)\n  --level-field F     JSON field of the level (default level)\n  --timestamp-field F field of the timestamp (default timestamp)\n  --key-field F       field of the sampling key (default trace_id)\n  --no-keep-errors    do not let error lines pass every sampler\n  --weights           add sample_weight to kept lines\n  -h, --help          show this help\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Reservoir,
    Rate,
    PerKey,
    Dedup,
}

struct Options {
    mode: Option<Mode>,
    size: usize,
    seed: u64,
    rate: f64,
    first: u64,
    then_every: u64,
    max_keys: usize,
    window_ms: u64,
    max_templates: usize,
    keep_errors: bool,
    weights: bool,
    help: bool,
    format: Format,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mode: None,
            size: 100,
            seed: 0,
            rate: 0.01,
            first: 10,
            then_every: 100,
            max_keys: 10_000,
            window_ms: 1_000,
            max_templates: 10_000,
            keep_errors: true,
            weights: false,
            help: false,
            format: Format::default(),
        }
    }
}

fn next_value<'a>(
    iter: &mut std::slice::Iter<'a, String>,
    name: &str,
) -> Result<&'a str, SamplerError> {
    iter.next()
        .map(String::as_str)
        .ok_or_else(|| SamplerError::config(&format!("{name} needs a value")))
}

fn number<T: FromStr>(
    iter: &mut std::slice::Iter<'_, String>,
    name: &str,
) -> Result<T, SamplerError> {
    next_value(iter, name)?
        .parse::<T>()
        .map_err(|_| SamplerError::config(&format!("{name} needs a valid number")))
}

fn parse_mode(text: &str) -> Result<Mode, SamplerError> {
    match text {
        "reservoir" => Ok(Mode::Reservoir),
        "rate" => Ok(Mode::Rate),
        "per-key" => Ok(Mode::PerKey),
        "dedup" => Ok(Mode::Dedup),
        _ => Err(SamplerError::config(
            "--mode must be reservoir, rate, per-key or dedup",
        )),
    }
}

fn parse_args(args: &[String]) -> Result<Options, SamplerError> {
    let mut options = Options::default();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let name = arg.as_str();
        match name {
            "--help" | "-h" => options.help = true,
            "--json" => options.format.json = true,
            "--no-keep-errors" => options.keep_errors = false,
            "--weights" => options.weights = true,
            "--mode" => options.mode = Some(parse_mode(next_value(&mut iter, name)?)?),
            "--size" => options.size = number(&mut iter, name)?,
            "--seed" => options.seed = number(&mut iter, name)?,
            "--rate" => options.rate = number(&mut iter, name)?,
            "--first" => options.first = number(&mut iter, name)?,
            "--then-every" => options.then_every = number(&mut iter, name)?,
            "--max-keys" => options.max_keys = number(&mut iter, name)?,
            "--window-ms" => options.window_ms = number(&mut iter, name)?,
            "--max-templates" => options.max_templates = number(&mut iter, name)?,
            "--message-field" => {
                next_value(&mut iter, name)?.clone_into(&mut options.format.message_field);
            }
            "--level-field" => {
                next_value(&mut iter, name)?.clone_into(&mut options.format.level_field);
            }
            "--timestamp-field" => {
                next_value(&mut iter, name)?.clone_into(&mut options.format.timestamp_field);
            }
            "--key-field" => {
                next_value(&mut iter, name)?.clone_into(&mut options.format.key_field);
            }
            other => {
                let shown: String = other.chars().take(40).collect();
                return Err(SamplerError::config(&format!("unknown option {shown}")));
            }
        }
    }
    Ok(options)
}

fn write_line(out: &mut impl Write, text: &str) -> Result<(), SamplerError> {
    out.write_all(text.as_bytes())?;
    out.write_all(b"\n")?;
    Ok(())
}

fn for_each_line(
    input: &mut impl BufRead,
    mut handle: impl FnMut(u64, &str) -> Result<(), SamplerError>,
) -> Result<(), SamplerError> {
    let mut buffer = Vec::new();
    let mut number = 0_u64;
    let limit = len_u64(MAX_LINE_BYTES) + 2;
    loop {
        buffer.clear();
        let read = input.by_ref().take(limit).read_until(b'\n', &mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        number += 1;
        if buffer.last() == Some(&b'\n') {
            buffer.pop();
        }
        if buffer.last() == Some(&b'\r') {
            buffer.pop();
        }
        if buffer.len() > MAX_LINE_BYTES {
            return Err(SamplerError::InputTooLarge {
                limit: MAX_LINE_BYTES,
            });
        }
        let text = String::from_utf8_lossy(&buffer);
        if text.trim().is_empty() {
            continue;
        }
        handle(number, &text)?;
    }
}

enum Stateless {
    Rate(RateSampler),
    PerKey(PerKeySampler),
}

impl Stateless {
    fn offer(&mut self, record: &Record) -> Result<Option<f64>, SamplerError> {
        match self {
            Self::Rate(sampler) => Ok(sampler.offer(record)),
            Self::PerKey(sampler) => sampler.offer(record),
        }
    }

    fn stats(&self) -> Stats {
        match self {
            Self::Rate(sampler) => sampler.stats(),
            Self::PerKey(sampler) => sampler.stats(),
        }
    }
}

fn run_stateless(
    mode: Mode,
    options: &Options,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<Stats, SamplerError> {
    let mut sampler = if mode == Mode::Rate {
        let rate = RateSampler::new(options.rate, options.seed)?;
        Stateless::Rate(rate.keep_errors(options.keep_errors))
    } else {
        let per_key = PerKeySampler::new(options.first, options.then_every)?;
        let per_key = per_key.keep_errors(options.keep_errors);
        Stateless::PerKey(per_key.max_keys(options.max_keys)?)
    };
    for_each_line(input, |number, line| {
        let mut record =
            Record::parse(line, &options.format).map_err(|error| error.at_line(number))?;
        if let Some(weight) = sampler.offer(&record)? {
            record.sample_weight = weight;
            write_line(output, &record.to_line(options.weights))?;
        }
        Ok(())
    })?;
    Ok(sampler.stats())
}

fn write_emission(
    output: &mut impl Write,
    emission: &Emission,
    weights: bool,
) -> Result<(), SamplerError> {
    match emission {
        Emission::Line(record) => write_line(output, &record.to_line(weights)),
        Emission::Summary(summary) => write_line(output, &summary.to_string()),
    }
}

fn write_emission_for(
    output: &mut impl Write,
    emission: &Emission,
    options: &Options,
) -> Result<(), SamplerError> {
    if let (true, Emission::Summary(summary)) = (options.format.json, emission) {
        let mut object = serde_json::Map::new();
        object.insert("message".to_owned(), summary.message.clone().into());
        object.insert("repeated".to_owned(), summary.repeated.into());
        object.insert("first".to_owned(), summary.first_ms.into());
        object.insert("last".to_owned(), summary.last_ms.into());
        if options.weights {
            object.insert("sample_weight".to_owned(), summary.repeated.into());
        }
        return write_line(output, &serde_json::Value::Object(object).to_string());
    }
    write_emission(output, emission, options.weights)
}

fn run_dedup(
    options: &Options,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<Stats, SamplerError> {
    let mut dedup = Deduplicator::new(options.window_ms, options.max_templates)?
        .keep_errors(options.keep_errors);
    for_each_line(input, |number, line| {
        let record = Record::parse(line, &options.format).map_err(|error| error.at_line(number))?;
        let now = record.timestamp_ms().unwrap_or(number);
        for emission in dedup.offer(now, &record)? {
            write_emission_for(output, &emission, options)?;
        }
        Ok(())
    })?;
    for emission in dedup.flush() {
        write_emission_for(output, &emission, options)?;
    }
    Ok(dedup.stats())
}

fn run_reservoir(
    options: &Options,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<Stats, SamplerError> {
    let mut pool: Reservoir<(u64, Record)> = Reservoir::new(options.size, options.seed)?;
    let mut passed: Vec<(u64, Record)> = Vec::new();
    for_each_line(input, |number, line| {
        let mut record =
            Record::parse(line, &options.format).map_err(|error| error.at_line(number))?;
        if options.keep_errors && record.level.is_error() && passed.len() < MAX_PASSED_ERRORS {
            record.sample_weight = 1.0;
            passed.push((number, record));
        } else {
            pool.offer((number, record));
        }
        Ok(())
    })?;
    let weight = pool.weight();
    let pool_stats = pool.stats();
    let mut kept = pool.into_items();
    for (_, record) in &mut kept {
        record.sample_weight = weight;
    }
    let passed_count = len_u64(passed.len());
    kept.extend(passed);
    kept.sort_by_key(|(number, _)| *number);
    for (_, record) in &kept {
        write_line(output, &record.to_line(options.weights))?;
    }
    Ok(Stats {
        seen: pool_stats.seen + passed_count,
        kept: len_u64(kept.len()),
        dropped: pool_stats.dropped,
        tracked: pool_stats.tracked,
        weight_sum: pool_stats.weight_sum + u64_to_f64(passed_count),
    })
}

fn execute(
    args: &[String],
    input: &mut impl BufRead,
    output: &mut impl Write,
    errors: &mut impl Write,
) -> Result<(), SamplerError> {
    let options = parse_args(args)?;
    if options.help {
        output.write_all(USAGE.as_bytes())?;
        return Ok(());
    }
    let mode = options
        .mode
        .ok_or_else(|| SamplerError::config("--mode is required"))?;
    let stats = match mode {
        Mode::Reservoir => run_reservoir(&options, input, output)?,
        Mode::Rate | Mode::PerKey => run_stateless(mode, &options, input, output)?,
        Mode::Dedup => run_dedup(&options, input, output)?,
    };
    writeln!(errors, "trysac-log-sampler: {stats}")?;
    Ok(())
}

/// Runs the command line with the given arguments (without the program name) and streams.
///
/// Writes the sampled lines to `output` and the totals to `errors`. Returns the exit code:
/// 0 on success, 2 for a usage or configuration error, 1 for bad input or an I/O failure.
pub fn run(
    args: &[String],
    input: &mut impl BufRead,
    output: &mut impl Write,
    errors: &mut impl Write,
) -> i32 {
    match execute(args, input, output, errors) {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(errors, "trysac-log-sampler: error: {error}");
            if matches!(error, SamplerError::InvalidConfig(_)) {
                2
            } else {
                1
            }
        }
    }
}
