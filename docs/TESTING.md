# Testing

## Running

```sh
cargo test
cargo run --locked --manifest-path scripts/check/Cargo.toml
```

`cargo test` runs the integration tests, the property tests and the documentation test. The second command runs the gates as CI runs them.

## Test files

- `tests/api.rs`: tests of the public API from outside the crate. It covers reservoir capacity and determinism from a seed, reservoir uniformity, the weighted `merge` checked over 20000 seeded runs with a 2 % tolerance, `RateSampler` decisions being consistent per key, the weight of kept error lines, `PerKeySampler` keeping the first lines and then one in N, and rejection of invalid configuration. It uses proptest.
- `tests/cli.rs`: tests of the command-line front end through `cli::run` and the built executable.
- The usage example in `README.md` runs as a documentation test, because `src/lib.rs` includes the README as its crate documentation.

## Policy

- Integration tests use only the public API and assert returned values and returned errors.
- Tests are deterministic: no network, no wall clock, no dependence on test order. Seeds are fixed.
- Each bug fix should start with a failing test that reproduces it.

## Layout

Integration tests live in `tests/`, one file per area. The crate's modules are not tested through private items from `tests/`.
