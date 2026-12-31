# Architecture

`trysac-log-sampler` is a small library with a thin command line over it. The library has one runtime dependency, `serde_json`, used for JSON Lines input and output.

## Modules

| Module | Role |
|---|---|
| `uniform` | `Reservoir<T>`: algorithm R with a seeded generator, and a weighted `merge` |
| `samplers` | `RateSampler` (seeded hash of the key) and `PerKeySampler` (count per key in a two-generation table) |
| `templating` | `Template::of`: a single pass over the characters, without regular expressions |
| `dedup` | `Deduplicator`: groups by a 128-bit template hash inside a window; summaries on expiry, rotation or flush |
| `records` | `Record`, `Level`, `Format` and timestamp parsing for plain text and JSON Lines |
| `failure` | `SamplerError` with the codes `invalid_config`, `invalid_input`, `input_too_large` and `io` |
| `metrics` | `Stats` |
| `cli` | `run(args, input, output, errors) -> i32`; `src/main.rs` only reads the arguments and streams and calls it |

## Decisions

- Memory is bounded by configuration. Key and template tables use two generations: when the newer one holds half of the limit, the older one is dropped. The deduplicator emits the pending summaries of the dropped generation first. The table never exceeds its limit.
- Time is an argument, never read from a clock, so results are deterministic. Text lines without a timestamp use their line number as the time.
- Sampling decisions use a fixed, seeded hash (FNV-1a with a SplitMix64 finalizer), so results repeat across runs and platforms.
- Input limits: 65536 bytes per line, 1024 bytes per key. The deduplicator keeps at most 1024 bytes of a message for its summary.
- The command line buffers at most 100000 error lines for the reservoir mode; beyond that, error lines are sampled like the others.

## Weights

The reservoir gives each kept item the weight `seen / kept`; error lines that pass in the command line have weight 1. The deduplicator emits lines of weight 1, and its summaries carry the `repeated` count of the lines they stand for, so totals equal the input. The rate sampler gives `1 / rate` and the per-key sampler gives `then_every` for the periodic lines; these are estimates, not exact counts.
