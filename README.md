# trysac-log-sampler

Log streams grow faster than anyone reads them, and keeping every line is expensive. Cutting lines without a record makes later counts wrong. This crate reduces a stream with reservoir, rate and per-key sampling, and collapses repeated messages inside a time window. Every sampler counts what it saw, kept and dropped, and kept lines can carry a `sample_weight`.

The library crate is `log_sampler`; the command is `log-sampler`. It has no network access and no background threads.

## Install

The package is not published to crates.io. Install the command from the repository:

```sh
cargo install --git https://github.com/Trysac/u613-log-sampler
```

Or depend on a local checkout in your `Cargo.toml`: `trysac-log-sampler = { path = "../u613-log-sampler" }`. The library is imported as `log_sampler`.

## Usage

```rust
use log_sampler::{Reservoir, Template};

let mut sample = Reservoir::new(3, 7).unwrap();
for line in 0..10 {
    sample.offer(line);
}
assert_eq!(sample.items().len(), 3);

let template = Template::of("user 42 took 13ms").unwrap();
assert_eq!(template.as_str(), "user <num> took <num>ms");
```

## Public API

| Type | What it does |
|---|---|
| `Reservoir<T>` | Uniform sample of fixed size, reproducible from a seed; `merge` weighs both sides by the items each has seen |
| `RateSampler` | Keeps a fraction of keys by a seeded hash, so all lines of one key stay together |
| `PerKeySampler` | Keeps the first lines of each key, then one of every `then_every`, with a limit of tracked keys |
| `Deduplicator` | Replaces equal templates inside a time window by the first line and a summary with `repeated`, `first` and `last` |
| `Template` | `Template::of` turns `user 42 took 13ms` into `user <num> took <num>ms`; also `<uuid>`, `<ip>`, `<hex>`, `<str>` |
| `Record`, `Format`, `Level` | A line read as plain text or JSON Lines, with configurable message, level, timestamp and key fields |
| `parse_timestamp_ms` | Reads epoch seconds, epoch milliseconds or RFC 3339 text as milliseconds |
| `Stats` | Totals: seen, kept, dropped, tracked and weight sum |
| `SamplerError` | Error type with a stable `code()`: `invalid_config`, `invalid_input`, `input_too_large` or `io` |

Configuration is checked when a sampler is built and returns `invalid_config`. Lines at level `error` or higher pass every sampler unless `keep_errors(false)` is set. Only the reservoir and the deduplicator keep the weights equal to the input count. For the deduplicator, a kept line weighs 1 and a summary weighs its `repeated` value.

## Command line

```sh
printf 'a\nb\nc\n' | log-sampler --mode reservoir --size 2 --seed 7
```

Modes are `reservoir`, `rate`, `per-key` and `dedup`. The sample goes to standard output in input order, and the totals go to standard error. Options include `--size`, `--seed`, `--rate`, `--first`, `--then-every`, `--max-keys`, `--window-ms`, `--max-templates`, `--json`, `--message-field`, `--level-field`, `--timestamp-field`, `--key-field`, `--no-keep-errors` and `--weights`. Run with `--help` for the full list. Exit codes: 0 on success, 2 for a usage or configuration error, 1 for bad input or an I/O failure.

## Limits

A line is limited to 65536 bytes and a key to 1024 bytes; larger input gives a typed error. Reservoir capacity is limited to 1000000, tracked keys to 10000000 and tracked templates to 1000000. JSON nesting is limited by `serde_json` (128 levels). In `reservoir` mode the command holds at most 100000 lines at level `error` or higher outside the sample; later ones compete for a place in it. Without a parsable timestamp, the deduplication window counts lines.

See [docs/SECURITY.md](docs/SECURITY.md) for the threat model.

## How to verify

```sh
cargo fmt --all --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test
cargo run --locked --manifest-path scripts/check/Cargo.toml
```

The usage example above runs as a documentation test under `cargo test`.

## Licence

MIT.
