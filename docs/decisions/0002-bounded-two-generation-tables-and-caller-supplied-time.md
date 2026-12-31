# Bounded two-generation tables and caller-supplied time

Status: accepted (generated, pending human review)

## Context

The samplers must handle streams of unknown length with memory fixed by configuration. A stream of two million distinct keys must not grow the key table, and an eviction scan on every insert would be too slow. Deduplication needs a notion of time that tests can control.

## Decision

Per-key counters and deduplication groups live in two hash maps (current and previous generation). When the current map reaches half of the limit it becomes the previous one and the older generation is dropped; the deduplicator emits the pending summaries of the dropped generation first. Time is passed in as milliseconds by the caller, taken from the record timestamp or the line number in the command line. Template groups are keyed by a 128-bit hash and keep only a truncated sample message.

## Consequences

The number of tracked entries never exceeds the configured limit and each line costs O(1). A forgotten key restarts from its first lines, and deduplication summaries can be delayed until the next equal line, a rotation or a flush. The 128-bit template hash has a negligible collision risk. No clock is read, so every test is deterministic.
