# Project record

## Objective

Reduce large log streams with uniform, reservoir, rate and per-key sampling, and collapse repeated messages inside a time window, while counting what was dropped so that later counts stay correct.

## Scope

- In scope: the public library API of the `log_sampler` crate and the `trysac-log-sampler` command that reads standard input and writes standard output, as documented in [README.md](../README.md).
- Plain text and JSON Lines input, with configurable message, level, timestamp and key field names.
- Out of scope: shipping logs to a service, tail-based trace sampling, and learning message templates with a model. Dependencies beyond the runtime `serde_json` need a recorded decision first.

## Timeline

| Date | Event                                                 |
| ---- | ----------------------------------------------------- |
| 2026 | Repository created from the factory utility template. |

## Effort metrics

Measured values only; a value that has not been measured stays "pending measurement".

| Metric                  | Value               |
| ----------------------- | ------------------- |
| Tokens (input / output) | 5047293 / 349445    |
| Hours (human)           | pending measurement |
| Cost (USD)              | 1.3006              |
