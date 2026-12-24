# resequencer-stream-bounds Specification

## Purpose
TBD - created by archiving change resequencer-stream-bounds. Update Purpose after archive.
## Requirements
### Requirement: Overflow-safe sequence cursor at u64::MAX

`StreamPolicy` SHALL track its expected sequence cursor without unchecked `u64` addition across `accept`, `drain_contiguous`, `GapPolicy::EmitPartial`, and `GapPolicy::DropAndLog`. Advancing past `u64::MAX` SHALL transition the cursor to an exhausted state strictly greater than every `u64` value—never panicking in debug builds, never wrapping to `0` in release builds, and never looping infinitely in `drain_contiguous`. Cursor updates SHALL be monotonic so neither concurrent gap timers nor late-only drains regress the cursor to a lower sequence number or leave the exhausted state.

#### Scenario: accept at u64::MAX advances to exhausted without wrap or panic

- **GIVEN** a `StreamPolicy` whose expected sequence cursor is `u64::MAX`
- **WHEN** an exchange with sequence `u64::MAX` is accepted
- **THEN** the exchange is emitted immediately, the cursor transitions to the exhausted state without panicking or wrapping to `0`, and a subsequent exchange with sequence `0` is NOT treated as the expected sequence

#### Scenario: drain_contiguous across u64::MAX stops at exhausted and does not touch buffered seq 0

- **GIVEN** a `StreamPolicy` with `dedup = false` whose expected sequence cursor is `u64::MAX - 1` and whose queue holds both `seq = 0` (buffered late arrival) and `seq = u64::MAX`
- **WHEN** an exchange with sequence `u64::MAX - 1` is accepted
- **THEN** `accept` emits `[u64::MAX - 1, u64::MAX]`, transitions the cursor to the exhausted state without looping or wrapping, and leaves `seq = 0` untouched in the queue

#### Scenario: EmitPartial gap timeout at u64::MAX - 1 drains u64::MAX and exhausts cursor

- **GIVEN** a `StreamPolicy` configured with `GapPolicy::EmitPartial` whose expected sequence cursor is `u64::MAX - 1` and whose queue holds `seq = u64::MAX`
- **WHEN** the gap timer for `u64::MAX - 1` fires
- **THEN** `seq = u64::MAX` is emitted via the driver channel and the cursor transitions to the exhausted state without panicking or wrapping to `0`

#### Scenario: EmitPartial gap timeout at u64::MAX exhausts cursor without panic

- **GIVEN** a `StreamPolicy` configured with `GapPolicy::EmitPartial` with a gap timer armed for missing sequence `u64::MAX`
- **WHEN** the gap timer for `u64::MAX` fires
- **THEN** the cursor transitions to the exhausted state without panicking or wrapping to `0` and no exchange is emitted

#### Scenario: DropAndLog gap timeout with max_seq == u64::MAX exhausts cursor without wrap or panic

- **GIVEN** a `StreamPolicy` configured with `GapPolicy::DropAndLog` whose expected sequence cursor is `1` and which receives an exchange with sequence `u64::MAX`
- **WHEN** the gap timer for `1` fires
- **THEN** the held exchange is dropped with a warning log, the cursor transitions to the exhausted state without panicking or wrapping to `0`, and a subsequent exchange with sequence `0` is NOT emitted as expected

#### Scenario: arrivals after cursor exhaustion are treated as late sequences

- **GIVEN** a `StreamPolicy` whose cursor is in the exhausted state
- **WHEN** an exchange with sequence `0` or `u64::MAX` is accepted
- **THEN** with `dedup = true` the exchange is ignored without buffering, and with `dedup = false` the exchange is handled by the bounded late-insertion path (not emitted immediately and without arming a gap timer)

#### Scenario: late-only DropAndLog drain does not regress the expected cursor

- **GIVEN** a `StreamPolicy` with `capacity = 1`, `dedup = false`, `CapacityPolicy::DropOldest`, `GapPolicy::DropAndLog`, and expected sequence cursor `5`, where `seq = 6` armed a gap timer for `5` and late `seq = 3` then evicted `6` from the queue
- **WHEN** the gap timer for `5` fires and `DropAndLog` drains `{3}` (`max_seq = 3 < 5`)
- **THEN** the held exchange is dropped with a warning log and the expected sequence cursor remains `5` rather than regressing to `4`

#### Scenario: stale gap timer firing after cursor exhaustion does not leave exhausted state

- **GIVEN** a `StreamPolicy` whose cursor has already transitioned to the exhausted state while a gap timer for an earlier `missing_seq < u64::MAX` fires under `GapPolicy::EmitPartial` or `GapPolicy::DropAndLog`
- **WHEN** the stale timer attempts to advance the cursor
- **THEN** the cursor remains in the exhausted state and does not regress to `missing_seq + 1` or `max_seq + 1`

### Requirement: Capacity enforcement on late arrivals when dedup is disabled

When `dedup` is `false` and an exchange arrives with a sequence number earlier than the current expected cursor (including when the cursor is exhausted), `StreamPolicy` SHALL enforce `self.capacity` and `self.on_capacity_exceeded` using the same bounded insertion rules as future sequences, guaranteeing `queue.len() <= self.capacity` at all times. Late arrivals SHALL NOT arm gap timers.

#### Scenario: late arrival within capacity is buffered when dedup is false

- **GIVEN** a `StreamPolicy` with `dedup = false`, `capacity = 2`, and expected sequence cursor `5` with an empty queue
- **WHEN** a late exchange with sequence `3` is accepted
- **THEN** the exchange is buffered in the queue (`queue.len() == 1`), nothing is emitted immediately, and no gap timer is armed

#### Scenario: late arrival at capacity under LogAndDrop drops incoming exchange

- **GIVEN** a `StreamPolicy` with `dedup = false`, `capacity = 2`, `CapacityPolicy::LogAndDrop`, expected sequence cursor `5`, and two entries already held in the queue
- **WHEN** a late exchange with a new sequence number `< 5` is accepted
- **THEN** the incoming exchange is dropped with a warning log, `queue.len()` remains `2`, and the existing queued entries remain intact

#### Scenario: late arrival at capacity under DropOldest evicts smallest queued sequence

- **GIVEN** a `StreamPolicy` with `dedup = false`, `capacity = 2`, `CapacityPolicy::DropOldest`, expected sequence cursor `5`, and queue holding sequences `6` and `7`
- **WHEN** a late exchange with sequence `3` is accepted
- **THEN** the smallest queued sequence (`6`) is evicted, sequence `3` is inserted, `queue.len()` remains `2`, and no new gap timer is armed

#### Scenario: late arrival overwriting an existing queued key at capacity preserves queue length without spurious eviction

- **GIVEN** a `StreamPolicy` with `dedup = false`, `capacity = 2`, expected sequence cursor `5`, and queue holding sequences `2` and `3`
- **WHEN** another late exchange with sequence `3` is accepted under either `CapacityPolicy::LogAndDrop` or `CapacityPolicy::DropOldest`
- **THEN** entry `3` is replaced in place, entry `2` is NOT evicted, and `queue.len()` remains `2`

### Requirement: Zero-capacity bound holds under all capacity policies

When `self.capacity` is `0`, `StreamPolicy` SHALL drop any exchange that would be inserted into `self.queue` (whether future or late with `dedup = false`) under every `CapacityPolicy` variant including `DropOldest`, SHALL emit a `warn!` log, SHALL NOT arm a gap timer, and SHALL maintain `queue.len() == 0`. Exchanges matching the expected sequence SHALL still emit immediately without queueing.

#### Scenario: capacity zero under DropOldest drops queued candidates without inserting

- **GIVEN** a `StreamPolicy` with `capacity = 0`, `dedup = false`, and `CapacityPolicy::DropOldest`
- **WHEN** a future exchange (`seq > expected`) or late exchange (`seq < expected`) is accepted
- **THEN** the exchange is dropped with a warning log, `queue.len()` remains `0`, and no gap timer is armed

#### Scenario: capacity zero still emits expected sequence immediately

- **GIVEN** a `StreamPolicy` with `capacity = 0` and expected sequence cursor `1`
- **WHEN** an exchange with sequence `1` is accepted
- **THEN** the exchange is emitted immediately, the cursor advances to `2`, and `queue.len()` remains `0`

