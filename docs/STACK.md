# Stack

## Used

| Tool | Why |
|---|---|
| Rust stable, edition 2024 | `rust-version` 1.88; one toolchain covers build, test, docs and format. |
| Cargo + Cargo.lock | Dependency management with crates.io checksums; gates build with `--locked`. |
| serde_json | The only runtime dependency; JSON Lines input and output. |
| rustfmt + clippy | The formatter and linter, run with `-D warnings`. |
| cargo test + proptest | Integration, documentation and property tests. proptest is a dev dependency. |

## Discarded

| Tool | Why not |
|---|---|
| Regular expressions | `Template::of` is a single hand-written pass over the characters, which keeps the crate small and its cost predictable. |
| cargo-tarpaulin | Its default engine needs ptrace, which Docker blocks by default. |
| cargo-fuzz | Needs nightly Rust; add a fuzz target when a parser warrants it. |
| Makefile / shell scripts for gates | Not portable to Windows; the gates are a Rust program in `scripts/check`. |
