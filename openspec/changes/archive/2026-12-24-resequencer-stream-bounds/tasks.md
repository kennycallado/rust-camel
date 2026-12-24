# Tasks: resequencer-stream-bounds

## camel-processor

### Task 1.1: Replace raw `u64` `next_expected` cursor with monotonic `SequenceCursor`

**Spec coverage:** Requirement `Overflow-safe sequence cursor at u64::MAX` (scenarios: accept at `u64::MAX`, `drain_contiguous` across `u64::MAX` with buffered `0`, `EmitPartial` at `u64::MAX - 1`, `EmitPartial` at `u64::MAX`, `DropAndLog` with `max_seq == u64::MAX`, arrivals after exhaustion, stale gap timer after exhaustion).

**Files:**
- `crates/camel-processor/src/resequencer/stream.rs` (modified)

**Steps:**
1. Add a private `enum SequenceCursor` above `StreamPolicy` in `crates/camel-processor/src/resequencer/stream.rs`:
   ```rust
   #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
   enum SequenceCursor {
       Expected(u64),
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
2. Change `StreamPolicy.next_expected` from `Mutex<u64>` to `Mutex<SequenceCursor>`, initialized to `Mutex::new(SequenceCursor::Expected(1))` in `StreamPolicy::new_cyclic`.
3. Update `StreamPolicy::next_expected(&self) -> SequenceCursor` to return the copied `SequenceCursor`, and replace `StreamPolicy::set_next_expected(&self, v: u64)` with monotonic `StreamPolicy::advance_next_expected(&self, candidate: SequenceCursor)` that updates `*guard = candidate` only when `candidate > *guard`.
4. Update `StreamPolicy::drain_contiguous(&self) -> Vec<Exchange>` to loop `while let SequenceCursor::Expected(seq) = expected`, remove `&seq` from `queue` (breaking on `None`), cancel the gap timer for `seq`, push the exchange, set `expected = SequenceCursor::after(seq)`, and at loop end write back monotonically (`if expected > *guard { *guard = expected; }`) while preserving lock ordering (`queue` -> brief `next_expected` read -> `cancel_gap_timer` -> brief `next_expected` writeback).
5. Update `StreamPolicy::drain_all_with_max(&self)` to return `(Vec<Exchange>, Option<u64>)` where `max_seq = keys.last().copied()`, eliminating the `0` sentinel for empty queues.
6. Update `StreamPolicy::spawn_gap_timer`:
   - In `GapPolicy::EmitPartial`, call `policy.advance_next_expected(SequenceCursor::after(missing_seq))` before `policy.drain_contiguous()`.
   - In the `_` (`GapPolicy::DropAndLog`) arm, destructure `let (held, Some(max_seq)) = policy.drain_all_with_max() else { return; };` and call `policy.advance_next_expected(SequenceCursor::after(max_seq))`.
7. Update `StreamPolicy::accept` to match `self.next_expected()`:
   - `SequenceCursor::Expected(exp) if seq == exp`: cancel gap timer for `exp`, call `self.advance_next_expected(SequenceCursor::after(seq))`, emit `input` plus `self.drain_contiguous()`.
   - `SequenceCursor::Expected(exp) if seq > exp`: retain the existing future-sequence insertion and gap-timer arming logic (capacity unification lands in Task 1.2).
   - `_` (`seq < expected` or `SequenceCursor::Exhausted`): log `expected = ?expected` in the `dedup == true` `tracing::debug!` call; retain `dedup == false` insertion (bounded in Task 1.2).
8. Update the three existing internal tests in `crates/camel-processor/src/resequencer/stream.rs` that read or write `next_expected` directly (`stream_gap_timeout_emit_partial` asserts `SequenceCursor::Expected(4)`; `stream_late_sequence_after_advance` assigns `SequenceCursor::Expected(5)` in both sub-cases).
9. Add the 7 executable unit tests listed below in `crates/camel-processor/src/resequencer/stream.rs` (`mod tests`), using `#[tokio::test(start_paused = true)]` and `tokio::time::timeout` over extracted `gap_handles` for all gap-timer tests (zero `tokio::time::sleep`, zero unbounded waits).

**Tests:**
- `stream_accept_u64_max_advances_to_exhausted_without_wrap`
  - `setup`: `StreamPolicy` with `capacity = 10`, `dedup = true`, `next_expected` set to `SequenceCursor::Expected(u64::MAX)`.
  - `action`: Call `policy.accept(mk_exchange(u64::MAX)).await`, then `policy.accept(mk_exchange(0)).await`.
  - `assert`: First call returns `[u64::MAX]`; `policy.next_expected() == SequenceCursor::Exhausted`; second call returns empty `Vec` (sequence `0` is not treated as expected).
  - `command`: `cargo test -p camel-processor --lib stream_accept_u64_max_advances_to_exhausted_without_wrap`
  - `expected`: Fails before implementation (debug overflow panic at `seq + 1` or compile error on `SequenceCursor`); passes after implementation.
- `stream_drain_contiguous_across_u64_max_preserves_buffered_zero`
  - `setup`: `StreamPolicy` with `capacity = 10`, `dedup = false`, `next_expected` set to `SequenceCursor::Expected(u64::MAX - 1)`, and `queue` seeded with `0` (late arrival) and `u64::MAX` (held future).
  - `action`: Call `policy.accept(mk_exchange(u64::MAX - 1)).await`.
  - `assert`: Returns exactly `[u64::MAX - 1, u64::MAX]`; `policy.next_expected() == SequenceCursor::Exhausted`; `queue` still contains key `0` and has `queue.len() == 1`.
  - `command`: `cargo test -p camel-processor --lib stream_drain_contiguous_across_u64_max_preserves_buffered_zero`
  - `expected`: Fails before implementation (debug overflow panic in `drain_contiguous`); passes after implementation.
- `stream_emit_partial_timeout_at_u64_max_minus_one_drains_and_exhausts`
  - `setup`: `#[tokio::test(start_paused = true)]`; `StreamPolicy` with `capacity = 10`, `gap_timeout_ms = 50`, `GapPolicy::EmitPartial`, `dedup = false`, wired with `mpsc::channel(16)`, `next_expected` set to `SequenceCursor::Expected(u64::MAX - 1)`.
  - `action`: Call `policy.accept(mk_exchange(u64::MAX)).await` (arms timer for `u64::MAX - 1`), extract the `JoinHandle` for `u64::MAX - 1` from `policy.gap_handles`, await it under `tokio::time::timeout(Duration::from_secs(5), handle)`, then read from `rx` under `tokio::time::timeout(Duration::from_secs(1), rx.recv())`.
  - `assert`: `handle` finishes `Ok(())` without panicking; `rx` receives `seq == u64::MAX`; `policy.next_expected() == SequenceCursor::Exhausted`; `policy.buffered() == 0`.
  - `command`: `cargo test -p camel-processor --lib stream_emit_partial_timeout_at_u64_max_minus_one_drains_and_exhausts`
  - `expected`: Fails before implementation (spawned task panics in `drain_contiguous`); passes after implementation.
- `stream_emit_partial_timeout_at_u64_max_exhausts_without_panic`
  - `setup`: `#[tokio::test(start_paused = true)]`; `StreamPolicy` with `capacity = 10`, `gap_timeout_ms = 50`, `GapPolicy::EmitPartial`, `dedup = false`, wired with `mpsc::channel(16)`, `next_expected` set to `SequenceCursor::Expected(u64::MAX)`.
  - `action`: Call `policy.spawn_gap_timer(u64::MAX)`, extract the `JoinHandle` for `u64::MAX` from `policy.gap_handles`, and await it under `tokio::time::timeout(Duration::from_secs(5), handle)`.
  - `assert`: `handle` finishes `Ok(())` without panicking; `policy.next_expected() == SequenceCursor::Exhausted`; `rx.try_recv()` returns `Err(TryRecvError::Empty)`.
  - `command`: `cargo test -p camel-processor --lib stream_emit_partial_timeout_at_u64_max_exhausts_without_panic`
  - `expected`: Fails before implementation (spawned task panics at `missing_seq + 1`); passes after implementation.
- `stream_drop_and_log_timeout_with_u64_max_exhausts_without_wrap`
  - `setup`: `#[tokio::test(start_paused = true)]`; `StreamPolicy` with `capacity = 10`, `gap_timeout_ms = 50`, `GapPolicy::DropAndLog`, `dedup = true` (default `next_expected == Expected(1)`).
  - `action`: Call `policy.accept(mk_exchange(u64::MAX)).await` (arms timer for `1`), extract the `JoinHandle` for `1` from `policy.gap_handles`, await it under `tokio::time::timeout(Duration::from_secs(5), handle)`, then call `policy.accept(mk_exchange(0)).await`.
  - `assert`: `handle` finishes `Ok(())` without panicking; `policy.buffered() == 0`; `policy.next_expected() == SequenceCursor::Exhausted`; `accept(0)` returns empty `Vec`.
  - `command`: `cargo test -p camel-processor --lib stream_drop_and_log_timeout_with_u64_max_exhausts_without_wrap`
  - `expected`: Fails before implementation (spawned task panics at `max_seq + 1`); passes after implementation.
- `stream_post_exhausted_arrivals_treated_as_late_for_dedup_on_and_off`
  - `setup`: Two `StreamPolicy` instances (`capacity = 10`, `next_expected = SequenceCursor::Exhausted`): one with `dedup = true`, one with `dedup = false`.
  - `action`: Send `mk_exchange(0)` and `mk_exchange(u64::MAX)` to both policies via `accept`.
  - `assert`: Both policies return empty `Vec` on every call and arm zero gap timers (`gap_tokens.is_empty()`). The `dedup = true` policy keeps `queue.len() == 0`. The `dedup = false` policy buffers keys `0` and `u64::MAX` (`queue.len() == 2`), and `next_expected()` stays `SequenceCursor::Exhausted` on both.
  - `command`: `cargo test -p camel-processor --lib stream_post_exhausted_arrivals_treated_as_late_for_dedup_on_and_off`
  - `expected`: Fails before implementation (`SequenceCursor::Exhausted` does not exist); passes after implementation.
- `stream_stale_gap_timer_after_exhausted_preserves_exhausted_cursor`
  - `setup`: `#[tokio::test(start_paused = true)]`; two `StreamPolicy` instances (`capacity = 10`, `gap_timeout_ms = 50`, `dedup = false`): one with `GapPolicy::EmitPartial` and one with `GapPolicy::DropAndLog`. On the `DropAndLog` instance, seed `queue` with `mk_exchange(2)` so `drain_all_with_max` returns `Some(2)` instead of exiting early. On both instances, arm a gap timer for `missing_seq = 1` via `spawn_gap_timer(1)`, extract each `JoinHandle` from `gap_handles`, then set `next_expected` to `SequenceCursor::Exhausted`.
  - `action`: Await both extracted handles under `tokio::time::timeout(Duration::from_secs(5), handle)`.
  - `assert`: Both handles finish `Ok(())`; both policies still report `policy.next_expected() == SequenceCursor::Exhausted` (neither regresses to `Expected(2)` or `Expected(3)`).
  - `command`: `cargo test -p camel-processor --lib stream_stale_gap_timer_after_exhausted_preserves_exhausted_cursor`
  - `expected`: Fails before implementation (`SequenceCursor::Exhausted` and monotonic `advance_next_expected` do not exist); passes after implementation.

**Acceptance:**
- Zero unchecked `+ 1` or `+= 1` increments on `u64` remain in `crates/camel-processor/src/resequencer/stream.rs`.
- `cargo test -p camel-processor --lib resequencer::stream` exits 0 with all existing and 7 new tests passing.
- `cargo fmt --check` and `cargo clippy -p camel-processor --all-targets -- -D warnings` exit 0.
- `cargo xtask lint-unwrap`, `cargo xtask lint-test-sleep`, and `cargo xtask lint-unbounded-wait` exit 0.

- [x] 1.1

### Task 1.2: Enforce unified bounded queue insertion (`insert_bounded`), `capacity == 0`, claims, and ADR-0012 census

**Spec coverage:** Requirement `Overflow-safe sequence cursor at u64::MAX` (scenario: late-only `DropAndLog` drain does not regress cursor); Requirement `Capacity enforcement on late arrivals when dedup is disabled` (all 4 scenarios); Requirement `Zero-capacity bound holds under all capacity policies` (all 2 scenarios); plus M4/I1 `dedup == true` payload preservation and `InFlightClaim` release pinning.

**Files:**
- `crates/camel-processor/src/resequencer/stream.rs` (modified)
- `crates/camel-processor/CONTEXT.md` (modified)

**Steps:**
1. Add private `StreamPolicy::insert_bounded(&self, queue: &mut BTreeMap<u64, Exchange>, seq: u64, input: Exchange) -> bool` in `crates/camel-processor/src/resequencer/stream.rs`:
   - If `self.capacity == 0`: emit `tracing::warn!` preceded by `// log-policy: handler-owned` (`seq = seq`, `capacity = self.capacity`, `"StreamPolicy: capacity is zero, dropping incoming exchange"`) and return `false` (dropping `input` synchronously).
   - If `!queue.contains_key(&seq) && queue.len() >= self.capacity`:
     - On `CapacityPolicy::DropOldest`: remove `oldest` via `queue.keys().next().copied()`, call `self.cancel_gap_timer(oldest)`, log `tracing::debug!(dropped_seq = oldest, "StreamPolicy: capacity exceeded, dropped oldest exchange")`, and drop the evicted exchange.
     - On `_` (`CapacityPolicy::LogAndDrop` and future variants): emit `tracing::warn!` preceded by `// log-policy: handler-owned` (`seq = seq`, `capacity = self.capacity`, `"StreamPolicy: capacity exceeded, dropping incoming exchange"`) and return `false` (dropping `input` synchronously).
   - Insert `(seq, input)` into `queue` (dropping any replaced exchange synchronously) and return `true`.
2. Refactor `StreamPolicy::accept` in `crates/camel-processor/src/resequencer/stream.rs`:
   - In the `SequenceCursor::Expected(exp) if seq > exp` arm: keep `if self.dedup && queue.contains_key(&seq)` early-return AHEAD of `self.insert_bounded(&mut queue, seq, input)` under the same `queue` lock so M4/I1 never overwrites an original held exchange. Only arm a gap timer for `exp` (`if !self.has_gap_timer(exp) { self.spawn_gap_timer(exp); }`) when `insert_bounded` returns `true`.
   - In the `_` (`seq < expected` or `SequenceCursor::Exhausted`) arm when `!self.dedup`: lock `self.queue`, call `self.insert_bounded(&mut queue, seq, input)`, and return `vec![]` without arming any gap timer.
3. Update `crates/camel-processor/CONTEXT.md` under `## ADR-0012 log-policy sites`:
   - Update the summary prose counts above the table from `28 hits` / `Twenty-eight sites: fourteen **(a) handler-owned** — eleven \`warn!\` sites` to `30 hits` / `Thirty sites: sixteen **(a) handler-owned** — thirteen \`warn!\` sites`.
   - Append two rows to the table citing symbol `StreamPolicy::insert_bounded` (no bare line numbers):
     - `| \`resequencer/stream.rs\` | \`StreamPolicy::insert_bounded\`, zero-capacity drop | (a) handler-owned | \`// log-policy: handler-owned\` — capacity is zero, dropping incoming exchange |`
     - `| \`resequencer/stream.rs\` | \`StreamPolicy::insert_bounded\`, capacity exceeded | (a) handler-owned | \`// log-policy: handler-owned\` — capacity exceeded, dropping incoming exchange |`
4. Add the 8 executable unit tests listed below in `crates/camel-processor/src/resequencer/stream.rs` (`mod tests`), attaching `camel_api::InFlightClaim::attach(&gauge)` to exchanges to assert synchronous claim release on drop, eviction, overwrite, and `capacity == 0`, and using `#[tokio::test(start_paused = true)]` + `tokio::time::timeout` over `gap_handles` for the `DropAndLog` test (zero `tokio::time::sleep`).

**Tests:**
- `stream_late_arrival_dedup_false_within_capacity_buffers_without_gap_timer`
  - `setup`: `StreamPolicy` with `capacity = 2`, `dedup = false`, `CapacityPolicy::LogAndDrop`, `next_expected` set to `SequenceCursor::Expected(5)`.
  - `action`: Call `policy.accept(mk_exchange(3)).await`.
  - `assert`: Returns empty `Vec`; `queue.len() == 1` with key `3`; `gap_tokens.is_empty()` is `true`.
  - `command`: `cargo test -p camel-processor --lib stream_late_arrival_dedup_false_within_capacity_buffers_without_gap_timer`
  - `expected`: Passes once late-arrival path preserves Camel 4.x buffering within capacity.
- `stream_late_arrival_dedup_false_capacity_log_and_drop`
  - `setup`: `InFlightGauge`; `StreamPolicy` with `capacity = 2`, `dedup = false`, `CapacityPolicy::LogAndDrop`, `next_expected` set to `SequenceCursor::Expected(5)`. Insert late exchanges `seq = 1` and `seq = 2` with attached `InFlightClaim`s so `queue.len() == 2` and `gauge.total() == 2`.
  - `action`: Call `policy.accept(ex_3_with_claim).await` for `seq = 3`.
  - `assert`: Returns empty `Vec`; `queue.len() == 2`; keys `1` and `2` remain intact and key `3` is absent; `gauge.total() == 2` (incoming `seq = 3` claim released immediately); `gap_tokens.is_empty()` is `true`.
  - `command`: `cargo test -p camel-processor --lib stream_late_arrival_dedup_false_capacity_log_and_drop`
  - `expected`: Fails before implementation (`queue.len()` grows to `3` and `gauge.total() == 3`); passes after implementation.
- `stream_late_arrival_dedup_false_capacity_drop_oldest`
  - `setup`: `InFlightGauge`; `StreamPolicy` with `capacity = 2`, `dedup = false`, `CapacityPolicy::DropOldest`, `next_expected` set to `SequenceCursor::Expected(5)`. Accept future exchanges `seq = 6` and `seq = 7` with attached `InFlightClaim`s (queue holds `{6, 7}`, gap timer armed for `5`, `gauge.total() == 2`).
  - `action`: Call `policy.accept(ex_3_with_claim).await` for late `seq = 3`.
  - `assert`: Returns empty `Vec`; `queue.len() == 2`; key `6` is evicted, keys `3` and `7` remain; `gauge.total() == 2` (evicted `seq = 6` claim released, `seq = 3` claim held); `gap_tokens.len() == 1` (only existing timer for `5`, no new gap timer armed).
  - `command`: `cargo test -p camel-processor --lib stream_late_arrival_dedup_false_capacity_drop_oldest`
  - `expected`: Fails before implementation (`queue.len()` grows to `3` and `6` is not evicted); passes after implementation.
- `stream_late_arrival_overwrite_at_capacity_preserves_len_and_releases_claim`
  - `setup`: `InFlightGauge`; run for both `CapacityPolicy::LogAndDrop` and `CapacityPolicy::DropOldest` on a `StreamPolicy` with `capacity = 2`, `dedup = false`, `next_expected = SequenceCursor::Expected(5)`. Buffer late `seq = 2` (body `"v2"`) and `seq = 3` (body `"v3-old"`) with attached `InFlightClaim`s (`queue.len() == 2`, `gauge.total() == 2`).
  - `action`: Call `policy.accept(ex_3_new_with_claim).await` for `seq = 3` (body `"v3-new"`).
  - `assert`: Returns empty `Vec`; `queue.len() == 2`; key `2` is NOT evicted; key `3` holds body `"v3-new"`; `gauge.total() == 2` (replaced `"v3-old"` claim released immediately).
  - `command`: `cargo test -p camel-processor --lib stream_late_arrival_overwrite_at_capacity_preserves_len_and_releases_claim`
  - `expected`: Fails before implementation (`LogAndDrop`/`DropOldest` mismatch or missing helper); passes after implementation.
- `stream_capacity_zero_drop_oldest_drops_future_and_late_and_releases_claims`
  - `setup`: `InFlightGauge`; `StreamPolicy` with `capacity = 0`, `dedup = false`, `CapacityPolicy::DropOldest`, `next_expected = SequenceCursor::Expected(5)`.
  - `action`: Call `policy.accept(ex_6_with_claim).await` (future) and `policy.accept(ex_3_with_claim).await` (late).
  - `assert`: Both return empty `Vec`; `queue.len() == 0`; `gap_tokens.is_empty()` is `true`; `gauge.total() == 0` (both claims released immediately).
  - `command`: `cargo test -p camel-processor --lib stream_capacity_zero_drop_oldest_drops_future_and_late_and_releases_claims`
  - `expected`: Fails before implementation (`queue.len()` becomes `2` instead of `0` and gap timer is armed); passes after implementation.
- `stream_capacity_zero_emits_expected_immediately`
  - `setup`: `StreamPolicy` with `capacity = 0`, `dedup = false`, `CapacityPolicy::LogAndDrop`, default `next_expected = SequenceCursor::Expected(1)`.
  - `action`: Call `policy.accept(mk_exchange(1)).await`.
  - `assert`: Returns `[1]`; `policy.next_expected() == SequenceCursor::Expected(2)`; `queue.len() == 0`.
  - `command`: `cargo test -p camel-processor --lib stream_capacity_zero_emits_expected_immediately`
  - `expected`: Passes both before and after implementation (guards against over-broad zero-capacity drop).
- `stream_dedup_held_future_seq_preserves_original_payload`
  - `setup`: `StreamPolicy` with `capacity = 2`, `dedup = true`, `CapacityPolicy::LogAndDrop`, default `next_expected = SequenceCursor::Expected(1)`.
  - `action`: Accept `seq = 5` with body `"first"`, then accept a redelivered `seq = 5` with body `"second"`.
  - `assert`: Second call returns empty `Vec`; `queue.len() == 1`; queued entry `5` still has body `"first"` (proving M4/I1 guard runs ahead of `insert_bounded`).
  - `command`: `cargo test -p camel-processor --lib stream_dedup_held_future_seq_preserves_original_payload`
  - `expected`: Fails if `insert_bounded` overwrites before the `dedup` check; passes with M4/I1 guard kept ahead of `insert_bounded`.
- `stream_drop_and_log_late_only_drain_does_not_regress_cursor`
  - `setup`: `#[tokio::test(start_paused = true)]`; `StreamPolicy` with `capacity = 1`, `gap_timeout_ms = 50`, `GapPolicy::DropAndLog`, `CapacityPolicy::DropOldest`, `dedup = false`, `next_expected = SequenceCursor::Expected(5)`.
  - `action`: Accept `mk_exchange(6)` (buffered, arms gap timer for `5`), extract the `JoinHandle` for `5` from `policy.gap_handles`, accept late `mk_exchange(3)` (`DropOldest` evicts `6` and inserts `3`), then await `handle` under `tokio::time::timeout(Duration::from_secs(5), handle)`.
  - `assert`: `handle` finishes `Ok(())`; `queue.len() == 0`; `policy.next_expected() == SequenceCursor::Expected(5)` (does NOT regress to `Expected(4)`).
  - `command`: `cargo test -p camel-processor --lib stream_drop_and_log_late_only_drain_does_not_regress_cursor`
  - `expected`: Fails before implementation (`6` not evicted on late arrival, or cursor regresses to `4`); passes after implementation.

**Acceptance:**
- `queue.len() <= self.capacity` holds across both `seq > expected` and `seq < expected && !self.dedup` (including post-exhaustion arrivals and `capacity == 0`) for every `CapacityPolicy` variant.
- `cargo test -p camel-processor` (full lib + integration tests) exits 0.
- `cargo fmt --check` and `cargo clippy -p camel-processor --all-targets -- -D warnings` exit 0.
- `cargo xtask lint-log-levels`, `cargo xtask lint-context-citations`, `cargo xtask lint-unwrap`, `cargo xtask lint-test-sleep`, and `cargo xtask lint-unbounded-wait` exit 0.

- [x] 1.2
