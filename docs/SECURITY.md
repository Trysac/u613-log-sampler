# Security notes

## Threat model

`trysac-log-sampler` is a library and a command with no network access, no background threads and no shell. It reads the lines it is given and writes sampled lines and totals.

### Defended

- **Unbounded memory from hostile input**: lines are limited to 65536 bytes, keys to 1024 bytes and templates to 65536 bytes. Key, template and reservoir tables are limited by configuration, and the per-key and template tables evict old entries. Oversized input returns `input_too_large`.
- **Panics on input**: invalid input returns a typed `SamplerError` (`invalid_input`, `input_too_large`, `invalid_config` or `io`) rather than panicking.
- **Invalid UTF-8 on the command line**: input bytes are converted with lossy UTF-8 decoding.
- **Deep JSON**: nesting is limited by `serde_json` (128 levels).
- **Memory safety**: the crate contains no `unsafe` code.

### Not defended

- **Adversarial key choice**: sampling decisions use a seeded, non-cryptographic hash. Anyone who knows the seed and can write log lines can choose keys that are always kept or always dropped. Do not use the sampler as a security control.
- **Eviction effects**: when a key or template table evicts entries, a forgotten key starts again from its first lines, so counts after eviction are approximate.
- **Secrecy of log content**: the sampler passes kept lines through unchanged, so any secret in a kept line is written to the output. It does not redact.
- **Resource use per line**: a stream of many distinct keys within the limits still costs CPU and memory up to the configured table sizes.

## Supply chain

The runtime dependency is `serde_json`. Builds use `Cargo.lock` with `--locked`. Dependency advisories are checked by the gates in `scripts/check`.

## Publishing

The package is not published to a registry. Releases are git tags.
