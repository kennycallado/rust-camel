# Design: resequencer-stream-bounds

**Tracking issue:** `rc-xfopf`
**References:** ADR-0029 (Resequencer continuation boundary), ADR-0032 (Exchange-data trust boundary), ADR-0012 (Log-level convention), ADR-0066 (Metrics collector binding and lifetime)

## Approach

All behavioral changes live inside `crates/camel-processor/src/resequencer/stream.rs`, with a companion update to the ADR-0012 log-policy census in `crates/camel-processor/CONTEXT.md`.

### 1. Overflow-safe monotonic sequence cursor (`SequenceCursor`)

An audit of `crates/camel-processor/src/resequencer/stream.rs` confirms exactly four arithmetic operations on untrusted `u64` sequence numbers:

- Line 128 (`drain_contiguous`): `expected += 1`
- Line 230 (`spawn_gap_timer`, `GapPolicy::EmitPartial`): `missing_seq + 1`
- Line 254 (`spawn_gap_timer`, `GapPolicy::DropAndLog`): `max_seq + 1`
- Line 307 (`accept`, `seq == expected`): `seq + 1`

No other arithmetic operations exist on sequence numbers in `stream.rs`.

Replace `next_expected: Mutex<u64>` with `next_expected: Mutex<SequenceCursor>`, where `SequenceCursor` is a private enum:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SequenceCursor {
    /// Expecting this specific sequence number.
    Expected(u64),
    /// Sequence space exhausted (advanced past `u64::MAX`).
    /// Strictly greater than every `Expected(u64)`.
    Exhausted,
}

impl SequenceCursor {
    fn after(seq: u64) -> Self {
        match seq.checked_add(1) {
            Some(next) => Self::Expected(next),
            None => Self::Exhausted,
        }
    }
}
```

Because Rust derives `Ord` in variant declaration order, `Expected(0) < Expected(1) < ... < Expected(u64::MAX) < Exhausted`. This gives three properties:

1. **Single checked increment:** `SequenceCursor::after(seq)` is the only increment in `stream.rs`. No unchecked `+ 1` remains anywhere in the file.
2. **Exact post-exhaustion semantics:** Once the cursor reaches `SequenceCursor::Exhausted` (mathematically `u64::MAX + 1`):
   - Every incoming `seq: u64` (including `0` and `u64::MAX`) satisfies `SequenceCursor::Expected(seq) < SequenceCursor::Exhausted` and is handled by the late/duplicate branch (`dedup == true` ignores it; `dedup == false` inserts via `insert_bounded`, without arming a gap timer, to be drained only on `flush()`).
   - `drain_contiguous` iterates `while let SequenceCursor::Expected(seq) = expected`. When `seq == u64::MAX` is removed and `expected` becomes `SequenceCursor::Exhausted`, the loop terminates immediately—never panicking, never wrapping to `0`, never looping infinitely, and never touching a `seq == 0` entry that may already sit in `self.queue` from an earlier `dedup == false` late arrival.
3. **Monotonic advancement:** Replace `set_next_expected` with `advance_next_expected(&self, candidate: SequenceCursor)` which updates `*guard = candidate` only when `candidate > *guard`. This prevents a concurrent stale gap timer or a `DropAndLog` timeout draining only buffered late entries (where `max_seq < expected`) from regressing `next_expected` backwards or un-exhausting `SequenceCursor::Exhausted`.

Update `drain_all_with_max(&self)` to return `(Vec<Exchange>, Option<u64>)` using `keys.last().copied()` (keys in `BTreeMap<u64, Exchange>` are sorted ascending), removing the `0` sentinel for empty queues. In `GapPolicy::DropAndLog`:

- If `drain_all_with_max` returns `(_, None)`, return immediately without changing `next_expected`.
- Otherwise call `policy.advance_next_expected(SequenceCursor::after(max_seq))`. When `max_seq == u64::MAX`, this transitions cleanly to `SequenceCursor::Exhausted`.

In `GapPolicy::EmitPartial`, call `policy.advance_next_expected(SequenceCursor::after(missing_seq))` followed by `policy.drain_contiguous()`. When `missing_seq == u64::MAX - 1`, `next_expected` advances to `Expected(u64::MAX)` and `drain_contiguous` drains `u64::MAX` (if held) and transitions to `Exhausted`. When `missing_seq == u64::MAX`, `next_expected` transitions directly to `Exhausted` and `drain_contiguous` returns empty.

Lock ordering in `drain_contiguous` remains unchanged (`queue` -> brief `next_expected` read -> brief `gap_tokens`/`gap_handles` in `cancel_gap_timer` -> brief `next_expected` monotonic writeback) so no lock-order inversion is introduced. At the duplicate/late `tracing::debug!` site (`stream.rs:317`), log `expected = ?expected` (using `SequenceCursor`'s `Debug` impl).

### 2. Unified bounded queue insertion (`insert_bounded`)

Extract a single private helper on `StreamPolicy` used by BOTH the future branch (`seq > expected`) and the late-with-`dedup == false` branch (`seq < expected` or `Exhausted`):

```rust
fn insert_bounded(
    &self,
    queue: &mut BTreeMap<u64, Exchange>,
    seq: u64,
    input: Exchange,
) -> bool
```

Rules enforced by the `seq > expected` guard and `insert_bounded`:

0. **Preserved M4/I1 `dedup == true` guard (ahead of `insert_bounded`):** In the `seq > expected` branch, the existing `if self.dedup && queue.contains_key(&seq)` early-return check MUST remain BEFORE calling `insert_bounded`, preserving the original held exchange without overwriting it when `dedup == true`. Consequently, `insert_bounded`'s in-place key overwrite in rule 2 applies only when `dedup == false`.
1. **Zero-capacity fail-closed guard:** If `self.capacity == 0`, log `warn!` annotated with `// log-policy: handler-owned` (ADR-0012 category (a)) and drop `input`, returning `false` under every `CapacityPolicy` variant (including `DropOldest`). This closes the existing `capacity == 0` + `DropOldest` hole where `queue.keys().next()` returned `None` and the subsequent `queue.insert` grew `queue.len()` to `1 > 0`.
2. **Existing-key overwrite without spurious eviction:** Check `if !queue.contains_key(&seq) && queue.len() >= self.capacity`. When `dedup == false` and `seq` is already present in `queue`, `queue.insert(seq, input)` replaces the existing value in place without increasing `queue.len()`, matching `BatchPolicy`'s `!buckets.contains_key(&key) && buckets.len() >= self.max_buckets` rule (`batch.rs:380`). The replaced `Exchange` is dropped synchronously, releasing its `InFlightClaim`, and `DropOldest` does not shrink the queue by evicting an unrelated entry.
3. **Capacity exceeded for a new key (`!queue.contains_key(&seq) && queue.len() >= self.capacity`):**
   - `CapacityPolicy::DropOldest`: remove the minimum sequence key (`queue.keys().next().copied()`), cancel its gap timer if any, drop the evicted exchange (releasing its `InFlightClaim`), log `debug!`, insert `(seq, input)`, and return `true`.
   - `CapacityPolicy::LogAndDrop` and any future `_` variant (`#[non_exhaustive]`): log `warn!` annotated with `// log-policy: handler-owned`, drop `input` (releasing its `InFlightClaim`), and return `false`.
4. **Gap timer arming:** Only the `seq > expected` branch arms a gap timer for `expected`, and only when `insert_bounded` returns `true`. Late arrivals (`seq < expected` or `Exhausted`) and dropped exchanges never arm a gap timer.

This guarantees the invariant `queue.len() <= self.capacity` unconditionally across every code path while preserving existing Camel 4.x `dedup == false` behavior (`S6`, `S8`) whenever capacity is available.

### 3. Log-policy census alignment

Add `// log-policy: handler-owned` above the two `warn!` sites in `StreamPolicy::insert_bounded` (zero-capacity drop and capacity-exceeded `LogAndDrop`, consistent with `BatchPolicy` in `crates/camel-processor/src/resequencer/batch.rs`). Update `crates/camel-processor/CONTEXT.md` under `## ADR-0012 log-policy sites` in two places:

- Add the two table rows citing symbol `StreamPolicy::insert_bounded` (valid under `lint-context-citations` Rule B; no bare line numbers per Rule C).
- Update the summary prose counts above the table to match (`28` -> `30` total hits, `14` -> `16` `(a) handler-owned` sites, `11` -> `13` `warn!` sites).

## Affected crates

- `camel-processor`:
  - `crates/camel-processor/src/resequencer/stream.rs`: introduce `SequenceCursor`, monotonic `advance_next_expected`, `Option<u64>` return in `drain_all_with_max`, unified `insert_bounded`, and comprehensive unit tests.
  - `crates/camel-processor/CONTEXT.md`: update the ADR-0012 log-policy census table with the new `resequencer/stream.rs` marker(s).

## Architecture boundaries

- **Data plane vs. control plane (ADR-0029, ADR-0032):** Sequence numbers come from untrusted data-plane exchanges via `sequence_expr`. Eliminating unchecked `u64 + 1` and bounding all queue insertions prevents data-plane input from crashing the actor/gap-timer tasks or exhausting heap memory, without coupling `StreamPolicy` to control-plane lifecycle or DSL validation.
- **Metrics and logging (ADR-0012, ADR-0066):** `StreamPolicy` keeps its existing signature without taking a `MetricsCollector` dependency. `ResequencerService` continues sampling `camel_queue_depth{queue="resequencer:<route>"}` via `policy.buffered()` (`queue.len()`), which is now strictly bounded by `self.capacity`. Capacity drops stay at `warn!` (`// log-policy: handler-owned`) or `debug!` (`DropOldest`).
- **In-flight claim accounting (`CONTEXT-MAP.md`):** Dropped incoming exchanges, evicted oldest exchanges, and overwritten duplicate exchanges are dropped synchronously inside `accept()`, releasing their `InFlightClaim` immediately.

## Alternatives considered

- **`saturating_add(1)` on `u64`:** Rejected. Saturating at `u64::MAX` leaves `next_expected == u64::MAX` after emitting `u64::MAX`, conflating "expecting `u64::MAX`" with "already passed `u64::MAX`" and allowing repeated emission of `u64::MAX`.
- **`wrapping_add(1)` on `u64`:** Rejected. Wrapping `u64::MAX + 1` to `0` collides with `seq == 0`, silently drains any buffered `seq == 0` in `drain_contiguous`, and resets sequence matching back to `0`.
- **Raw `Option<u64>` (`None` = exhausted):** Rejected. Rust's standard `Ord` for `Option<u64>` orders `None < Some(_)`, opposite to mathematical exhaustion (`> u64::MAX`), inviting comparison bugs in monotonic cursor updates. `SequenceCursor` makes the order explicit and compiler-checked.
- **Internal `u128` cursor:** Rejected. Avoids `u64` overflow, but permits `2^128 - 2^64 - 1` invalid states above `u64::MAX + 1` and still relies on raw `+ 1` arithmetic rather than expressing exhaustion in the type system.
- **Rejecting `capacity == 0` in DSL / constructor:** Rejected for this change. Changing `StreamPolicy::new_cyclic` to return `Result` or adding a load-time DSL error would cross into `camel-dsl`/`camel-core`/`camel-api` and break callers; handling `capacity == 0` fail-closed in `insert_bounded` enforces the bound for every caller with zero API breakage.
- **Dropping all `seq < expected` when `dedup == false`:** Rejected. Breaks documented Camel 4.x `dedup == false` insertion semantics covered by existing unit tests (`S6`, `S8`).
