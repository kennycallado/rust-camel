# Proposal: resequencer-stream-bounds

**Tracking issue:** `rc-xfopf`

## Why

`StreamPolicy` in `crates/camel-processor/src/resequencer/stream.rs` violates the Exchange-data trust boundary (ADR-0032) in two ways when processing untrusted sequence numbers extracted from an `Exchange`:

1. **Unchecked `u64 + 1` overflow:** Four sites increment an untrusted `u64` sequence cursor without overflow checks — `drain_contiguous` (`stream.rs:128`), `GapPolicy::EmitPartial` (`stream.rs:230`), `GapPolicy::DropAndLog` (`stream.rs:254`), and `accept` (`stream.rs:307`). A single exchange with `seq == u64::MAX` panics in debug builds and wraps `next_expected` to `0` in release builds, colliding with `seq == 0` or draining buffered `0`.
2. **Capacity bypass when `dedup == false`:** When `seq < expected` and `dedup == false` (`stream.rs:322-327`), `accept` inserts into `self.queue` without enforcing `self.capacity` or `self.on_capacity_exceeded`, allowing unbounded `BTreeMap` memory growth. Also, `capacity == 0` under `CapacityPolicy::DropOldest` fails to evict from an empty queue and still inserts.

## What Changes

**Included (`camel-processor`):**

- Replace the raw `u64` `next_expected` cursor in `StreamPolicy` with an overflow-safe, monotonic cursor that transitions to an exhausted state strictly greater than `u64::MAX` when advancing past `u64::MAX`.
- Unify bounded queue insertion in `StreamPolicy` so both future arrivals (`seq > expected`) and late arrivals when `dedup == false` (`seq < expected`, including post-exhaustion arrivals) enforce `self.capacity` and `self.on_capacity_exceeded` (including `capacity == 0`).
- Preserve existing Camel 4.x `dedup == false` buffering semantics when capacity permits, and preserve `InFlightClaim` release on dropped, evicted, and overwritten exchanges.
- Add ADR-0012 `// log-policy: handler-owned` annotations on `StreamPolicy` capacity-drop `warn!` sites and update the census table in `crates/camel-processor/CONTEXT.md`.
- Add unit tests in `camel-processor` covering `u64::MAX` across `accept`, `drain_contiguous`, `EmitPartial`, and `DropAndLog`, plus bounded `dedup == false` late arrivals across all `CapacityPolicy` variants and `capacity == 0`.

**Excluded:**

- No public API or signature changes to `StreamPolicy`, `ResequencerService`, `camel-api`, `camel-dsl`, or `camel-core`.
- No dead-letter sink wiring (deferred per ADR-0029) and no load-time `capacity == 0` DSL rejection.

## Acceptance criteria

- All four unchecked `u64 + 1` increments in `crates/camel-processor/src/resequencer/stream.rs` (lines 128, 230, 254, 307) are eliminated; `seq == u64::MAX` never panics in debug builds, never wraps to `0` in release builds, and never loops infinitely in `drain_contiguous`.
- `self.capacity` and `self.on_capacity_exceeded` are enforced identically on `seq < expected && !self.dedup` and `seq > expected`, guaranteeing `queue.len() <= self.capacity` for every `capacity: usize` (including `0`).
- Existing `dedup == false` tests (`S6`, `S8`) and `InFlightClaim` residency tests continue to pass without regression.
- Unit tests in `camel-processor` cover `u64::MAX` across `accept`, `drain_contiguous`, `EmitPartial`, and `DropAndLog`; monotonic cursor non-regression on late-only `DropAndLog` drains and post-`Exhausted` stale timers; and `dedup == false` capacity bounds under `LogAndDrop`, `DropOldest`, key overwrite at capacity, and `capacity == 0`.
- `cargo test -p camel-processor` and all workspace quality gates pass.

## Risk budget

Low risk. Scope is confined to private internals of `StreamPolicy` in `camel-processor` and the log-policy census in `crates/camel-processor/CONTEXT.md`. Out of bounds: breaking public constructors, changing `ResequenceMode::Stream` config schemas, or altering normal (`seq < u64::MAX`, within-capacity) resequencing order.
