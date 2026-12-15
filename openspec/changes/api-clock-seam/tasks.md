# Tasks: api-clock-seam

## camel-api (clock module)

### Task 1.1: Port `clock.rs` with the full native test suite

**Files:**
- `crates/camel-api/src/clock.rs` (new)
- `crates/camel-api/src/lib.rs` (modified — one line: `pub mod clock;`)
- `crates/camel-api/Cargo.toml` (modified — dev-dependencies only)

**Steps:**
1. In `crates/camel-api/Cargo.toml`, change the dev-dependency tokio line to
   `tokio = { workspace = true, features = ["macros", "rt", "rt-multi-thread", "test-util", "time"] }`
   (adds `test-util` for `start_paused`/`advance`; production dependencies untouched).
2. Create `crates/camel-api/src/clock.rs` from spike commit `05ad40439`
   (`git -C /home/kenny/dev/rust-camel show 05ad40439:crates/camel-api/src/clock.rs`):
   module rustdoc (native/WASI passthrough; JS backend only on
   `cfg(all(target_arch = "wasm32", target_os = "unknown"))`; sleep via `setTimeout` not
   clock arithmetic; parity list — all verbatim from the spike) PLUS one NEW rustdoc
   addition the spike lacks: an UNVERIFIED list enumerating the four JS-host behaviours
   from the blessed spec scenario (`setTimeout` firing, drop-to-`clearTimeout`
   cancellation, zero-duration/timeout parity, `performance.now` monotonicity) — the
   frozen-clock caveat text is verbatim, the UNVERIFIED list is new. The cfg-gated
   re-exports (`std::time::{Instant, SystemTime, UNIX_EPOCH}`,
   `tokio::time::{sleep, timeout}`, `tokio::time::error::Elapsed` on native/WASI;
   `web_time` + `self::wasm` on JS), `MAX_TIMER_CHUNK` and `timer_chunks` under
   `#[cfg(any(test, all(target_arch = "wasm32", target_os = "unknown")))]`, and the
   `mod wasm` JS implementation are verbatim from the spike.
3. Add the two new free functions the spike lacked, gated with the module's full literal
   predicate (NO `cfg(not(js))` shorthand — that pseudo-cfg would wrongly compile the
   native items on the JS target and collide with `mod wasm`, and no in-mission gate
   compiles that target): on native/WASI, under
   `#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]`, add
   `pub fn now() -> Instant { Instant::now() }` and
   `pub fn wall_now() -> SystemTime { SystemTime::now() }` with rustdoc on both (one-line
   contract each; `missing_docs` is not a workspace lint, so only the ratchet lint would
   catch them later); on JS, under the module's
   `#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]` gate, the `web_time`
   equivalents (`web_time::Instant::now()` / `web_time::SystemTime::now()`), keeping the
   documented signatures `now() -> clock::Instant`, `wall_now() -> clock::SystemTime`.
4. Port the spike's `#[cfg(test)]` module verbatim (five `timer_chunks` tests) and add the
   new tests listed below in the same module. The port plus its tests land together and
   run green once step 6 compiles the crate — this is a characterization port, not a
   red-green cycle: the only "red" available before step 5 wires `pub mod clock;` is the
   vacuous unwired-compile failure, so no TDD phase is claimed here.
5. In `crates/camel-api/src/lib.rs`, add `pub mod clock;` to the alphabetical module list,
   immediately after `pub mod claim_check;` and before `pub mod component_metadata;`
   (root `pub use` re-exports are Task 1.2 — do not add them here).
6. Run `cargo test -p camel-api` (with
   `CARGO_TARGET_DIR=/home/shared/tmp/api-clock-seam/target`), then
   `cargo fmt --check --all` and `cargo clippy -p camel-api --all-targets -- -D warnings`;
   fix findings.

**Tests:** (executable spec — command for all: `cargo test -p camel-api`)

Ported from the spike (expected: pass immediately after steps 2–3):
- `zero_duration_has_no_chunks`: `timer_chunks(Duration::ZERO)` → count == 0.
- `short_durations_are_one_chunk`: 1500 ms → `[1500 ms]`; `MAX_TIMER_CHUNK` → one chunk.
- `long_durations_are_split_without_loss_and_no_chunk_overflows`: `MAX*3 + 7 ms` → 4
  chunks, each ≤ MAX, sum == input.
- `sub_millisecond_remainders_round_up_not_to_zero`: 400 µs → `[1 ms]`; 2.3 ms → `[3 ms]`.
- `the_longest_duration_terminates_in_bounded_chunks`: `Duration::MAX` first 3 chunks ==
  `[MAX; 3]` (lazy iterator, bounded prefix only).

New boundary test (spec delta "Extreme durations" scenario):
- `i32_max_plus_submillis_rounds_up_to_next_millisecond_chunk`: setup none; act
  `timer_chunks(MAX_TIMER_CHUNK + Duration::from_micros(400)).collect::<Vec<_>>()`;
  assert `== vec![MAX_TIMER_CHUNK, Duration::from_millis(1)]` (sum equals the request
  rounded up to the next whole millisecond).

New async tests (all `#[tokio::test(start_paused = true)]`, all call the seam via
`crate::clock::` paths so no locally-bound `tokio::time::sleep` exists for
`lint-test-sleep`; design.md "Probes" P1–P4 are the verified patterns):
- `zero_duration_sleep_completes_without_waiting`: act `clock::sleep(Duration::ZERO).await`
  and read `tokio::time::Instant::now()` before/after; assert the paused clock did not
  advance (delta == Duration::ZERO) and the await returned.
- `timeout_prefers_ready_future_when_both_ready` (P2): arrange `oneshot::channel::<()>`,
  `let fut = clock::timeout(Duration::from_millis(1), async move { rx.await })`,
  `tokio::pin!(fut)`; act poll once via `poll_fn` whose closure maps the inner poll to
  `Poll::Ready(inner_was_pending)` (so `poll_fn` itself completes without advancing
  anything); assert that first poll was `Pending`; `tx.send(())`; then
  `tokio::time::advance(Duration::from_millis(1)).await`; then one decisive poll that
  CANNOT be re-polled: `poll_fn(|cx| Poll::Ready(fut.as_mut().poll(cx))).await` (the
  closure wraps the inner poll in `Poll::Ready(...)` so `poll_fn` completes even when the
  inner poll is `Pending` — with `use std::task::Poll;`), then assert the captured result
  is `Poll::Ready(Ok(Ok(())))` (future-first wins; deadline-first regression yields
  `Poll::Ready(Err(Elapsed))`). Never let a paused-time poll pass `Pending` through the
  wrapper — Tokio auto-advance would poll it again and hide which side fired.
- `zero_deadline_timeout_passthrough` (P1, separate passthrough test — not an order
  proof): act `clock::timeout(Duration::ZERO, async { 42u8 }).await`; assert `Ok(42u8)`.
- `dropped_pending_timer_delivers_no_expiry_signal` (P3): arrange two identical
  `Box::pin`ed sleep-and-signal futures (each: `clock::sleep(10s).await` then
  `oneshot::Sender::send("fired")`); poll both once via one-shot `poll_fn`s (closure
  maps inner poll to `Poll::Ready(was_pending)`); assert both `Pending`; act drop the
  negative control, `tokio::time::advance(Duration::from_secs(10)).await`, then poll the
  positive control exactly ONCE through a `Poll::Ready(...)`-wrapping `poll_fn`
  (`poll_fn(|cx| Poll::Ready(f1.as_mut().poll(cx))).await` — same wrapper as P2, so a
  `Pending` inner poll cannot be re-polled by auto-advance); assert the captured result
  is `Poll::Ready(())` (a late timer would surface as `Poll::Ready(Pending)`... i.e. the
  wrapper returns `Ready` with the still-`Pending` inner poll inside) and its receiver
  `try_recv() == Ok("fired")` (harness observes expiry); assert the dropped
  receiver `try_recv()` is `Err(TryRecvError::Closed)` (no expiry signal). Do NOT use
  `tokio::pin!` for the negative control — dropping that wrapper does not drop the future
  (probe P3 trap, recorded in design.md).
- `native_round_trip_of_each_free_function`: all under `start_paused`; assert
  `clock::now()` returns a `clock::Instant` that is non-decreasing across a
  `clock::sleep(Duration::from_millis(1))` + `advance(1ms)` sequence, where the sleep
  future is held in a `Box::pin`, polled once to `Pending` before `advance`, and its
  first post-advance poll is captured through a `Poll::Ready(...)`-wrapping `poll_fn`
  and asserted `Poll::Ready(())` (no awaiting to completion, no `Pending` pass-through);
  `clock::wall_now()`
  returns a `clock::SystemTime` whose `duration_since(UNIX_EPOCH)` is `Ok` and greater
  than 1_000_000_000 s; `clock::timeout(Duration::from_millis(1),
  clock::sleep(Duration::from_secs(3600)))` is polled once to `Pending`, then after
  `advance(1ms)` its next poll is captured through a `Poll::Ready(...)`-wrapping
  `poll_fn` and asserted `Poll::Ready(Err(_))` (deadline elapsed, future not); and `let r: Result<u8, clock::Elapsed> = clock::timeout(Duration::ZERO,
  async { 1u8 }).await` resolves `Ok(1u8)` without any `advance` (zero-deadline
  passthrough; awaiting this is safe — the timer never registers a future delay).

**Acceptance:**
- `cargo test -p camel-api` exit 0 with every test above passing.
- `cargo clippy -p camel-api --all-targets -- -D warnings` exit 0.
- `cargo fmt --check --all` exit 0.
- `cargo xtask lint-unwrap` exit 0 (use `expect("reason")` outside tests, plain `unwrap`
  only inside `#[cfg(test)]`).
- `cargo xtask lint-test-sleep` exit 0 (ratchet unchanged — tests bind `clock::sleep`,
  never `tokio::time::sleep` or `std::thread::sleep`).
- `cargo xtask lint-missing-docs-ratchet` exit 0 (both new pub fns have rustdoc).
- No crate other than `camel-api` modified; production `[dependencies]` unchanged; the
  lib.rs diff in this task is the single `pub mod clock;` line.
- Spec scenarios covered by this task: native passthrough, zero-duration sleep, sub-ms
  rounding, extreme-duration chunking (incl. the `i32::MAX ms + 400 µs` boundary), timeout
  precedence (P2) + zero-deadline passthrough, dropped-pending-timer, frozen-clock caveat
  (module rustdoc).

- [x] 1.1

### Task 1.2: Wire crate-root re-exports

**Files:**
- `crates/camel-api/src/lib.rs` (modified)
- `crates/camel-api/src/clock.rs` (modified — one test added)

**Steps:**
1. Add the crate-root re-export in `lib.rs`'s `pub use` section between the `claim_check`
   and `component_metrics` blocks (~line 85, alphabetical — NOT near line 125, which is
   the `health` block):
   `pub use clock::{Elapsed, now, sleep, timeout, wall_now};`.
   `Instant`, `SystemTime`, and `UNIX_EPOCH` stay qualified under `clock::` (crate root
   must not shadow std prelude names — design.md port deviation 4).
2. Add the root-resolution test below to `clock.rs`'s `#[cfg(test)]` module.
3. Run `cargo test -p camel-api`, `cargo fmt --check --all`,
   `cargo clippy -p camel-api --all-targets -- -D warnings`.

**Tests:**
- `crate_root_reexports_resolve` (`cargo test -p camel-api`), added to `clock.rs`'s
  `#[cfg(test)]` module exactly as:
  ```rust
  #[tokio::test(start_paused = true)]
  async fn crate_root_reexports_resolve() {
      use crate::clock::{Instant, SystemTime, UNIX_EPOCH};

      let _: Instant = crate::now();
      let _: SystemTime = crate::wall_now();
      assert!(SystemTime::now().duration_since(UNIX_EPOCH).is_ok());
      let r: Result<u8, crate::Elapsed> = crate::timeout(Duration::ZERO, async { 1u8 }).await;
      assert_eq!(r, Ok(1u8));
      crate::sleep(Duration::ZERO).await;
  }
  ```
  All six root names (`clock`, `Elapsed`, `now`, `sleep`, `timeout`, `wall_now`) resolve
  at the crate root; the import is used (bare-name ascriptions), so `unused_imports`
  stays clean under `-D warnings`, and the types remain module-scoped.

**Acceptance:**
- `cargo test -p camel-api` exit 0 (all Task 1.1 tests still green).
- `cargo clippy -p camel-api --all-targets -- -D warnings` exit 0; `cargo fmt --check
  --all` exit 0.
- `git -C <worktree> diff` over this task shows only `lib.rs` (one `pub use` line) and the
  new test in `clock.rs`.
- Spec scenario covered by this task: crate-root re-exports resolve.

- [x] 1.2

### Task 1.3: Target-gated JS dependencies + Cargo.lock edges + graph checks

**Files:**
- `crates/camel-api/Cargo.toml` (modified)
- `Cargo.lock` (modified)

**Steps:**
1. In `crates/camel-api/Cargo.toml`, append to the EXISTING
   `[target.'cfg(all(target_arch = "wasm32", target_os = "unknown"))'.dependencies]`
   block (which already holds `getrandom`/`uuid` from rc-kbu4x.2 — do not touch those
   lines) with a NEW comment (the spike has none above these deps; content below) and
   three deps:
   ```toml
   # The JavaScript clock/timer backend (camel_api::clock): web-time for the
   # clocks, gloo-timers (plain setTimeout) for sleep, wasm-bindgen-futures
   # for the local task bridge. WASI targets keep std/Tokio and must not
   # pull these in.
   web-time = "1"
   gloo-timers = { version = "0.3", features = ["futures"] }
   wasm-bindgen-futures = "0.4"
   ```
2. Refresh the lock edges from the worktree:
   `CARGO_TARGET_DIR=/home/shared/tmp/api-clock-seam/target cargo update -p camel-api`
   (or any cargo command that re-resolves); confirm `Cargo.lock` now lists
   `web-time`, `gloo-timers`, and `wasm-bindgen-futures` under the camel-api package's
   dependency list, and that the Cargo.lock diff contains ONLY those three camel-api
   dependency edges — no other package version bumps, additions, or removals. Do NOT
   hand-edit Cargo.lock.
3. Run the three graph checks from design.md "Wasm compile proof":
   - `cargo tree --locked --offline -p camel-api --target wasm32-wasip2` → grep count of
     `web-time|gloo-timers|wasm-bindgen-futures` must be 0;
   - `cargo tree --locked --offline -p camel-api --target wasm32-unknown-unknown` → the
     three crates MUST appear (graph-level gating evidence);
   - `cargo tree --locked --offline -p camel-api` (native host) → count must be 0.
4. Verify the FINAL locked state (after the manifest and lockfile edits):
   `CARGO_TARGET_DIR=/home/shared/tmp/api-clock-seam/target cargo check --locked
   -p camel-api` exit 0 and `CARGO_TARGET_DIR=/home/shared/tmp/api-clock-seam/target
   cargo test --locked -p camel-api` exit 0 (lock consistent, whole suite green on the
   locked graph — not just the pre-edit state).

**Tests:**
- The three `cargo tree` invocations above ARE the executable tests (exit 0 + grep
  counts 0 / present / 0 respectively), plus the locked-state pair from step 4
  (`cargo check --locked -p camel-api`, `cargo test --locked -p camel-api`, both exit 0).
  Record the tree output counts and the locked-pair exit codes in the task report.

**Acceptance:**
- The three graph checks match their expected counts; the Cargo.lock diff holds only the
  three camel-api dependency edges.
- `cargo check --locked -p camel-api` and `cargo test --locked -p camel-api` exit 0;
  `git -C <worktree> diff --stat` shows only `crates/camel-api/Cargo.toml` and
  `Cargo.lock` changed in this task.
- `getrandom`/`uuid` lines and the production dependency table are byte-unchanged.
- Spec scenarios covered by this task: WASI pulls none of the JS crates (wasip2 tree
  count 0), native builds are unaffected (native tree count 0 + locked check/test).

- [x] 1.3

## Docs

### Task 2.1: Document the seam (api-reference bullet + camel-api CONTEXT.md)

**Files:**
- `docs/src/api-reference.md` (modified)
- `crates/camel-api/CONTEXT.md` (modified)

**Steps:**
1. `docs/src/api-reference.md`, extend the `camel-api` docs.rs bullet (currently "core
   types: `Exchange`, `Message`, ...") by appending `, and the target-neutral clock seam
   `clock` (`now`, `wall_now`, `sleep`, `timeout`)` to the backtick list, keeping the
   line's existing style.
2. `crates/camel-api/CONTEXT.md`: add a short `## Clock` section (after the existing
   contract sections, before `## Language` if the structure allows; otherwise directly
   after `## Language`'s vocabulary block — match the file's section conventions) stating,
   in the file's existing prose style: the four free functions and what each returns; that
   native/WASI re-export std/Tokio unchanged with Tokio's own sleep/timeout semantics;
   that the JS backend exists only on `wasm32-unknown-unknown` and THERE ONLY the
   duration semantics differ from Tokio (sub-millisecond sleep remainders round up to the
   next whole millisecond and sleeps longer than `i32::MAX` ms are chunked — native/WASI
   have neither, they are Tokio passthrough); the JS-backend-only contract points (zero
   duration immediate, future-first `timeout`, drop cancels); the frozen-clock caveat (a
   monotonic clock may not advance during CPU-only execution on some JS hosts — the
   reason sleep is timer-based); and the verification boundary: the JS compile check is
   deferred (no local wasm target, no configured CI lane) and JS-host runtime behaviour is
   UNVERIFIED without a JS host. Keep it under ~25 lines; no new vocabulary terms
   (CONTEXT-MAP.md already assigns clocks/timers to the host-capability vocabulary).
3. Do NOT touch any other docs file; ADRs and `docs/ARCHITECT.md` are out of scope.

**Tests:**
- Prose task — executable check: `cd docs && mdbook test` exit 0 (no link or doctest
  breakage introduced); `grep -c "clock" docs/src/api-reference.md` ≥ 1 and
  `grep -c "^## Clock" crates/camel-api/CONTEXT.md` == 1.

**Acceptance:**
- `mdbook test` exit 0 (run from `docs/`; this change touches `docs/**`, so
  `doc-guide-test` applies at the gate too).
- Both files' diffs limited to the described additions; English prose (ste-writing style:
  short sentences, active voice, one term per thing).
- Spec scenario covered by this task: frozen-clock caveat (CONTEXT.md prose).

- [x] 2.1
