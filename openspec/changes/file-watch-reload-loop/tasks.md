# Tasks: file-watch-reload-loop

Single phase (design.md `## Phases`). Frozen spec contract: rule-closed
spec gate on hash `sha256:473612ff52ff7b1cc8909178e7da57fa93c5598bed7940784844efc0e9c5b850`
(e_opus ruling 2026-12-23). Tasks land in order; Task 1 is the first
STAGE 3 commit and must delete the temporary `probe823` module
(`rg probe823 crates/` must return nothing before parking).

## camel-core

### Task 1.1: Source-side event filter in `forward_watch_event` + real-fs regression tests replacing `probe823`

**Files:**
- `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs` (modified)

**Steps:**
1. In `forward_watch_event` (reload_watcher.rs ~line 1227), restructure the
   body: match on `res`; for `Ok(event)`, FIRST check
   `event.need_rescan()` (notify `Flag::Rescan`, kernel IN_Q_OVERFLOW
   mapping) — if true, `overflow_flag.store(true, Ordering::Release)` +
   `overflow_wake.notify_one()` and return WITHOUT queueing the event.
2. Still inside the `Ok(event)` arm and AFTER the rescan check, apply the
   classification gate `is_reload_kind(&event)`: if false, return WITHOUT
   queueing and WITHOUT arming the flag (Access/Other events are dropped at
   the source). Forward `Ok` events whose kind is Create/Modify/Remove and
   all `Err(e)` values unchanged into `tx.try_send` (existing overflow
   flag/wake path untouched).
3. Update the doc comment on `forward_watch_event` to state the three-lane
   contract: rescan notice → arm recovery, never queued; kind-rejected →
   dropped, never queued, never arms; CRMR + errors → queued.
4. DELETE the entire `mod probe823` block at the end of the tests
   module (delimited by the `// ==== Mission 823 probe` comment markers)
   — it is replaced by the regression tests added in step 5.
5. Add a test-only loop-idle acknowledgment seam (the drained-state
   witness; nothing in production behavior changes):
   - `run_reload_loop` gains a trailing parameter
     `idle_tx: Option<watch::Sender<u64>>`. Restructure the first-event
     wait so the acknowledgment is sent only after the queue is observed
     EMPTY WITHOUT regressing shutdown responsiveness: poll
     `event_rx.try_recv()` in a drain loop (classifying each event
     exactly as today), and check the shutdown token at EVERY drain
     iteration (`is_cancelled()` → return `Ok(())`) — the drain never
     blocks (`try_recv` only), so a producer streaming
     classification-inert events cannot starve shutdown polling. When
     the drain returns `Empty` — the queue is observed empty — send
     `last + 1` on `idle_tx` if the option is `Some` AND
     `overflow_flag.load(Ordering::Acquire)` is false, THEN park on the
     existing cancellation-first `recv()` select (shutdown / recv / wake
     branches unchanged; an event arriving between the empty observation
     and the park is a genuinely new event). Parked there ⇒ queue empty,
     flag clear, no debounce or backoff active — exactly the frozen
     drained preconditions. Production callers pass `None`.
   - Thread the option through `watch_and_reload_inner`;
     `watch_and_reload_with_barriers_and_factory` (pub(crate), test-only)
     gains the same trailing parameter; `watch_and_reload_with_barriers`
     keeps its public signature and passes `None` internally; the
     production `watch_and_reload` path passes `None`.
   - Update ALL existing call sites to pass `None` as the new trailing
     argument (mechanical one-line change per site): the retained
     direct-drive `run_reload_loop` tests AND the retained
     `spawn_saturation_watcher` helper's
     `watch_and_reload_with_barriers_and_factory` call (~line 1545).
     Acknowledgments are per-park: at rest the loop acks once and stays
     parked, so the quiet window can assert the acknowledgment is FRESH
     (sent after all prior work) and UNCHANGED across the window.
6. Add real-fs regression tests to the existing tests module, reusing the
   existing helpers (`wait_for_condition`, `await_ready`, `stop_watcher`,
   `e2e_route_id`) via `watch_and_reload_with_barriers_and_factory` with
   a counting publish hook AND a counting discovery closure (increments
   on EVERY discovery invocation, including aborted passes — publication
   hooks miss aborted passes, so the quiet-window assertion counts
   discovery invocations), a discovery closure that reads EVERY route
   file with `fs::read` before returning
   `Ok(Vec::<RouteDefinition>::new())` (those reads are the loop fuel and
   are REQUIRED in every real-fs test below), and `Some(idle_tx)` for
   the drained witness:
   - `over_64_folders_settles_zero_passes_in_quiet_window`: 65 subdirs
     `d00`..`d64` under one temp root, each with `route.yaml`; register a
     `FakeReloadTarget` for a distinct route id in the global
     `TemplateReloadRegistry`; spawn via
     `watch_and_reload_with_barriers_and_factory` with `Some(idle_tx)`;
     `await_ready`. Establish the drained state BEFORE timing with the
     bounded idle acknowledgment: `wait_for_condition(idle counter >= 1,
     5 s)` — the ack is sent only after the queue is observed empty and
     the flag is clear (the frozen drained preconditions, witnessed
     directly, not inferred from counters); also assert `pass_count == 0`
     and `discovery_count == 0` at that moment. The quiet window uses a
     FRESH acknowledgment: record `idle_seq` at window start and assert
     it is UNCHANGED over the window (a parked loop acks once and stays
     parked; any wake would mean an event was processed). Then run one
     bounded 2 s quiet window (sleep annotated `// allow-test-sleep:
     measurement window`): assert `idle_seq` unchanged, discovery_count
     delta == 0 (counts aborted passes too), and pass delta == 0.
   - `one_edit_runs_exactly_one_pass_over_65_folders`: same setup and
     idle-ack drained gate; after it holds, `fs::write` one subdir's
     `route.yaml` with new content;
     `wait_for_condition(pass counter > baseline, 5 s)`; then a bounded
     500 ms observation window (annotated sleep): assert pass counter
     stayed at baseline+1 and discovery_count delta == 1 (the edit's
     single pass, no more).
   Real-fs burst responsiveness is OWNED by the retained
   `real_fs_burst_over_64_folders_stays_responsive` (marker-based); do
   NOT add a new burst test — overflow timing from untracked-file
   bursts is not controllable in real fs, and recovery counts are owned
   by the synthetic Task 1.2 tests.
   All tests use `#[tokio::test(flavor = "multi_thread",
   worker_threads = 2)]`, unique route ids via `e2e_route_id()`, and
   `stop_watcher` for shutdown. Every `tokio::time::sleep` line carries
   `// allow-test-sleep: measurement window`; synchronization uses
   `wait_for_condition` bounds only (lint-unbounded-wait).

**Tests:**
- `forward_watch_event_drops_access_events_without_arming_overflow`:
  fresh channel (capacity 8) + flag + wake → forward an
  `EventKind::Access(Open(Any))` event → `rx.try_recv()` errors (empty),
  `flag.load()` false.
- `forward_watch_event_rescan_notice_arms_recovery_and_is_not_queued`:
  fresh channel + flag + wake → forward
  `Event::new(EventKind::Other).set_flag(Flag::Rescan)` → flag true,
  `rx.try_recv()` errors (notice never queued), AND a `wake.notified()`
  future resolves within a BOUND —
  `tokio::time::timeout(Duration::from_secs(1), wake.notified())` returns
  `Ok` (a missing or lost wake FAILS the test on the bound instead of
  hanging it). End-to-end tie: a
  second test `rescan_notice_runs_one_recovery_pass` builds the direct
  `run_reload_loop` harness (Task 1.2 scaffold), calls
  `forward_watch_event` with ONLY the rescan notice (nothing queued),
  and asserts exactly one recovery pass ran (`pass_count == 1`) and the
  loop then parks — the notice arms recovery, not a batch.
- `forward_watch_event_still_forwards_create_modify_remove_and_errors`:
  fresh channel → forward one Create, one Modify, one Remove event and one
  `Err` → all four readable in order from `rx`.
- `single_overflow_via_failed_send_recovers_exactly_once` (new owner of
  the spec's exactly-once scenario — the retained
  `run_reload_loop_recovers_overflow_without_queued_event` stays
  unchanged as the flag-arm regression): real `mpsc::channel(8)`; with
  the receiver held (never polled), deliver 8 kind-eligible
  classification-INERT events (Modify on an untracked noise path like
  `/noise/n`) through `forward_watch_event` — they queue; deliver a 9th
  → its `try_send` FAILS inside `forward_watch_event` (the failed-send
  shape) and arms the flag; hand `rx` to the direct `run_reload_loop`
  harness → because the overflow swap precedes the first receive
  (rc-03kjn contract: overflow alone triggers recovery even when no
  queued event starts a batch), the loop runs EXACTLY one recovery pass
  FIRST, then drains the 8 queued noise events (all classify None) and
  parks. Assert `pass_count == 1` after a bounded advance, then a
  further bounded advance with the channel still open produces no
  second pass (no re-arm loop). This test PASSES on today's code — it
  is added as the dedicated owner of the failed-send exactly-once
  contract, protecting it while the filter lands.
- `over_64_folders_settles_zero_passes_in_quiet_window`: as specified in
  step 5 → drained gate holds, zero pass delta over the quiet window.
- `one_edit_runs_exactly_one_pass_over_65_folders`: as specified → exactly
  one pass for one settled edit, then stable.
- command: `cargo test -p camel-core --lib reload_watcher`
- expected before implementation: the two Access/rescan unit tests fail
  (Access currently reaches the channel; rescan currently queues);
  `over_64_folders_settles_zero_passes_in_quiet_window` fails (startup
  overflow sustains the loop — the stability gate never settles);
  `forward_watch_event_still_forwards_create_modify_remove_and_errors`
  and `single_overflow_via_failed_send_recovers_exactly_once` pass today
  (forwarding is unchanged; failed-send recovery already works — the
  tests lock contracts that must survive the filter). Task 1 is green
  when ALL pass.

**Acceptance:**
- `cargo test -p camel-core --lib` exits 0.
- `rg probe823 crates/` returns nothing.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo xtask lint-test-sleep` and `cargo xtask lint-unbounded-wait`
  exit 0.

- [x] 1.1

### Task 1.2: Recovery backoff in `run_reload_loop` (6th consecutive recovery defers by `max(debounce, 50 ms)`)

**Files:**
- `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs` (modified)

**Steps:**
1. In `run_reload_loop` (~line 719), add at the top:
   `const MAX_CONSECUTIVE_RECOVERIES: u32 = 5;`,
   `const RECOVERY_BACKOFF_FLOOR: Duration = Duration::from_millis(50);`,
   `let mut consecutive_recoveries: u32 = 0;`,
   `let mut backoff_warned = false;`.
2. Restructure the loop-top overflow handling so the flag stays armed
   through the deferral AND a producer cannot bypass the backoff by arming
   between the observation and the consume. At the top of each iteration:
   - If `consecutive_recoveries >= MAX_CONSECUTIVE_RECOVERIES`: consume the
     flag ONLY through the armed-observed path — check
     `overflow_flag.load(Ordering::Acquire)`; if FALSE, skip (do NOT
     swap — a late arm stays armed and its stored wake handles it at a
     later loop top); if TRUE, log `tracing::warn!` ONCE (`backoff_warned`
     guard; subsequent hits `tracing::debug!`) naming the threshold and
     the deferral, then await a cancellation-biased
     `tokio::time::sleep(debounce.max(RECOVERY_BACKOFF_FLOOR))` (select
     against the shutdown token exactly like the existing park sites; on
     cancellation return `Ok(())`). DO NOT swap or clear the flag during
     the sleep — it stays armed, and notices arriving during the sleep
     cannot extend the fixed deadline. AFTER the sleep completes, consume
     with `overflow_flag.swap(false, Ordering::AcqRel)`; if it returns
     true, run the recovery body and increment the counter.
   - Below the threshold (`consecutive_recoveries < MAX`): keep the
     original single `overflow_flag.swap(false, Ordering::AcqRel)` gate —
     when it returns true, run the recovery body and increment. rc-03kjn
     behavior unchanged.
   Recovery is deferred once, never dropped; a false load at threshold
   never consumes an arm that did not pass through the backoff.
3. Increment `consecutive_recoveries` after every executed recovery body;
   reset `consecutive_recoveries = 0` and `backoff_warned = false` at
   every point a classified batch is processed (both the
   `has_full_pass_trigger` branch and the dev-target branch — reset after
   the batch has been classified, before dispatch).
4. Update `run_reload_loop`'s doc comment: recovery remains unconditional;
   consecutive recoveries with no classified batch are counted; from the
   sixth on each next recovery defers by `max(debounce, 50 ms)`; the
   pending-rescan flag stays armed across the deferral (consumed only by
   the swap that runs the deferred recovery); a notice during the backoff
   does not restart the deadline; a classified batch resets the count.

**Tests:** (all `#[tokio::test(start_paused = true)]` — deterministic
simulated clock following the retained `run_reload_loop_keeps_batch_on_
stale_wake` pattern; gap measurements sample `tokio::time::Instant::now()`
inside the counting closure, NOT wall clock. `wait_for_condition` polls on
wall time and does NOT drive paused timers, so these tests advance time
explicitly instead: bounded `tokio::time::sleep` advances, each line
annotated `// allow-test-sleep: paused-clock advance`, followed by direct
asserts on counters, timestamps, log capture, and dispatch logs)
- `sustained_overflow_recoveries_are_backed_off_not_spinning`: direct
  `run_reload_loop` harness (retained pattern, line ~2780, with the new
  trailing `idle_tx` parameter set to `None`):
  `CamelContext`, provider `make_dev_map(&[("r1", &["/tmpl/a.html"])])`,
  debounce 20 ms (floor makes the effective backoff 50 ms), reload pass
  wrapped to push `tokio::time::Instant::now()` into a `Mutex<Vec<_>>`.
  TWO schedules, and the deferral deadline is measured from DEFERRAL
  START (the arm's fire time), never from the previous pass:
  - Arms 1..=5 (below threshold — immediate recovery): fire arm k
    (`flag.store(true, Release)` + `wake.notify_one()`), advance 1 ms,
    assert `pass_count == k` exactly.
  - Arm 6 (first threshold arm — deferred): fire arm 6, advance 20 ms
    (< the 50 ms deadline), assert `pass_count == 5` STILL and
    `flag.load()` true — a non-deferred recovery would already have made
    it 6, so the 20 ms without a pass proves the deferral started; then
    advance a further 40 ms (total ≥ 50 ms from deferral start) and
    assert `pass_count == 6`; assert pass 6's timestamp − arm 6's fire
    timestamp is within [50 ms, 75 ms] (50 ms deadline measured from
    deferral start, bounded above by the advance schedule).
  - Arms 7 and 8 (threshold, FRESH arms fired only after pass 6/7
    respectively — a mid-deferral notice coalesces into the pending
    recovery through the single-slot Notify permit and could never
    exercise the DEBUG path): each fresh arm must prove its OWN
    deferral, not just completion — fire arm k, advance 20 ms (< the
    50 ms deadline), assert `pass_count == k − 1` STILL (the recovery is
    pending inside its backoff; an immediate recovery that only logged
    DEBUG would already have made it k and fails this assertion), then
    advance past the deadline and assert `pass_count == k`. No equality
    assertion on gaps 6→7 / 7→8 (they include inter-arm idle); the
    deferral schedule is proven by
    arm 6's measurement and each fresh arm's 60 ms completion.
  Asserts overall: 8 passes total (recovery continues while pressure
  continues); SETTLEMENT observed with the channel OPEN — after arm 8's
  pass, advance a further bounded slice (e.g. 200 ms) WITHOUT dropping
  `tx` and assert `pass_count` stays 8 (no re-arm loop while the channel
  remains connected); only then `drop(tx)` and assert the joined loop
  returns `Ok(())`.
- `backoff_warns_once_then_debug_and_deadline_does_not_restart`: stays
  `#[tokio::test(start_paused = true)]`; call `ensure_global_tracing_
  default()` FIRST (a small tests-module helper: install a no-op global
  default subscriber if none is set, so per-test dispatch composition is
  deterministic). Build the capture as a minimal
  `tracing_subscriber::Layer` whose `on_event` pushes `(Level, message)`
  pairs into an `Arc<Mutex<Vec<(Level, String)>>>` (tracing-subscriber is
  already a regular dependency of camel-core; no new dev-dependency);
  compose it as `tracing_subscriber::registry().with(layer)` wrapped in
  a `tracing::Dispatch`; drive the loop with
  `futures::future::join(loop_fut, driver).with_subscriber(dispatch)
  .await` under a scoped `use tracing::instrument::WithSubscriber;` —
  the loop future MUST be polled inside the join and never
  `tokio::spawn`ed, so events emitted while the watcher task is polled
  are captured. Fire arms
  1..=6 sequentially (advance + exact
  pass-count assert each). Assert the WARN message appears EXACTLY once
  (at arm 6's deferral). AFTER pass 6 has completed, fire a FRESH arm 7
  (a mid-deferral notice would coalesce into pass 6 through the
  single-slot Notify permit and could never exercise DEBUG): advance
  through its backoff, assert pass 7, and assert the capture contains at
  least one DEBUG-level hit for the deferral while WARN remains exactly
  once. Deadline non-restart: fire arm 8, and DURING its 50 ms deferral
  (after a 20 ms advance, pass still == 7) fire another notice (store +
  notify); advance past the original deadline; assert pass 8's timestamp
  − arm 8's timestamp == 50 ms ± scheduling on the simulated clock (NOT
  extended by the mid-deferral notice) and the flag is consumed (false)
  only at the recovery.
- `backoff_uses_debounce_when_above_floor`: same harness with debounce
  300 ms (> the 50 ms floor); fire arms 1..=6; assert gap(pass 5 → pass
  6) == 300 ms ± scheduling — the debounce IS the backoff when larger.
- `backoff_resets_after_classified_batch_route_file`: same harness; fire
  overflows 1..=6 (gap 5→6 floored at 50 ms); send a classified batch
  through the channel (`tx.send(Ok(route_file_event("routes/a.yaml")))` —
  RouteFile). The batch's own full pass consumes a pass slot: advance and
  assert `pass_count == 7` (batch pass). THEN fire overflow #7, advance,
  assert `pass_count == 8`; assert gap(pass 7 → pass 8) < 45 ms (no
  floor — the classified batch reset the counter; without the reset the
  counter stays ≥5 and the gap would be ≥50 ms).
- `backoff_resets_after_classified_batch_dev_target`: same harness with a
  registered target and a dispatch-logging closure; fire overflows 1..=6;
  snapshot the dispatch log length `L` (recoveries 1..6 already logged
  "r1", so length-based waits are the only discriminating gate); send a
  classified DevTarget event through the channel (Modify on the tracked
  `/tmpl/a.html` path); advance and wait for the dispatch log length to
  exceed `L` (the batch's own completed dispatch beyond the recovery
  baseline); fire overflow #7, advance, assert its recovery gap < 45 ms
  after that batch processing — both classified batch kinds reset.
- `deferred_recovery_picks_up_edit_dropped_under_pressure`: direct-drive
  with a registered `FakeReloadTarget` (route "r1") whose
  `set_tracked_path` is called with the tracked file BEFORE any arm (the
  target records payloads only when a tracked path is configured) and a
  dispatch closure that logs the route AND commits through the target
  (`target.commit(Box::new(FakeStaged))`); fire arms 1..=5 sequentially,
  each gated on ITS OWN completed dispatch (`tokio::time::sleep` advance
  then assert `target commits >= k`) so single-slot `Notify` permit
  coalescing cannot collapse arms; also assert `pass_count >= 5`. Edit
  the tracked file to content "dropped-edit-marker" (the edit's
  notification is never delivered through the channel — it is consumed
  as the overflow arm #6). Fire arm #6 and assert BEFORE the backoff
  expires: advance 20 ms (< 50 ms) and assert `pass_count == 5` AND no
  payload contains the marker (no early recovery, no marker without the
  deferred recovery); then advance past the 50 ms deadline; assert
  `pass_count == 6` AND a `commit_payload` contains "dropped-edit-marker"
  — the marker is attributed to pass 6 (passes 1..5 predate the edit by
  the commits gate: their payload reads completed before the edit, since
  `FakeReloadTarget::commit` reads the file before incrementing
  `commits`). ROUTE-FILE dropped-edit discovery: the `reload_pass`
  closure reads a real temp route file `<tmp>/routes/a.yaml` via
  `fs::read_to_string` and pushes `(pass_index, content)` into a
  `Mutex<Vec<(usize, String)>>`; BEFORE arm 6, write `route-edit-marker`
  to that file (next to the template edit); at the 20 ms pre-deadline
  check assert NO entry in that log contains `route-edit-marker`; after
  the deadline assert pass 6's entry (pass_index == 6) contains it —
  proving the deferred FULL pass discovered the dropped route-file edit
  (the template-commit marker alone proves template dispatch, not
  route-file discovery).
- `run_reload_loop_recovers_overflow_without_queued_event` (existing):
  must still pass unchanged — one overflow → exactly one recovery pass.
- `recovery_runs_after_in_flight_batch_settles` (new owner for
  recovery-after-batch ordering): direct harness with a registered
  target whose dispatch-logging closure records
  `(route_id, pass_count_at_dispatch)` — the closure samples the pass
  counter when the dispatch future starts, so the log discriminates
  ordering. Send the classified RouteFile event through the channel
  (`tx.send(Ok(route_file_event("routes/a.yaml")))`), advance 5 ms
  (< the 20 ms debounce), and assert `pass_count == 0` — the consumer
  has received the event and entered the debounce drain (a scheduled
  loop with an empty channel would have parked idle; a pass at 0 would
  mean the event was never received). THEN fire the overflow arm (store
  + notify) while the drain window is open, advance past the debounce
  deadline (total ≥ 20 ms since the send), and assert `pass_count == 2`.
  Assert the recovery's dispatch entry for "r1" records
  `pass_count_at_dispatch == 2`: if the recovery had preempted (run
  before the batch pass), its dispatch would have sampled 1. The batch
  retains its own pass and the recovery follows it; a further bounded
  advance with the channel open produces no further passes.
- command: `cargo test -p camel-core --lib reload_watcher`
- expected before implementation: `sustained_overflow_recoveries_are_
  backed_off_not_spinning`, `backoff_warns_once_then_debug_and_deadline_
  does_not_restart`, `backoff_uses_debounce_when_above_floor`,
  `backoff_resets_after_classified_batch_route_file`,
  `backoff_resets_after_classified_batch_dev_target`, and
  `deferred_recovery_picks_up_edit_dropped_under_pressure` fail (no
  backoff exists today); `recovery_runs_after_in_flight_batch_settles`
  passes today (ordering already correct) — Task 2 is green when ALL
  pass.

**Acceptance:**
- `cargo test -p camel-core --lib` exits 0.
- `cargo test -p camel-core --lib --features test-support` exits 0.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.

- [x] 1.2

### Task 1.3: Lane verification + park hygiene

**Files:**
- none (verification-only task; no file changes — if any check fails, the
  fix belongs to Task 1.1/1.2 re-dispatch, not a new file edit here)

**Steps:**
1. Run the camel-core integration lane:
   `cargo test -p camel-core --test hot_reload` — exit 0.
2. Run the hexagonal boundary lane:
   `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`
   — exit 0.
3. Run the camel-core lib lane with the feature-gated surface:
   `cargo test -p camel-core --lib --features test-support` — exit 0.
4. Run the declared camel-test deadline-ordering lane (camel-core is a
   listed trigger in AGENTS.md `## COMPONENT LANES`):
   `cargo test -p camel-test --features integration-sql --test
   sql_deadline_ordering` — exit 0.
5. Run `rg probe823 crates/` — zero hits (tasks.md's own historical
   mention is outside `crates/` and is not scanned).
6. Run `openspec validate file-watch-reload-loop --type change --json` —
   valid true.
7. Run the placeholder scan as ONE line with a self-exclusion:
   `rg -n "TBD|TODO|implement later|fill in details"
   openspec/changes/file-watch-reload-loop/tasks.md | rg -v "rg -n"`
   — zero output lines (the pipe excludes the scan command's own line).

**Tests:**
- verification-only; the commands above are the executable checks.

**Acceptance:**
- All seven step commands return the expected results (exit 0 / zero
  hits / valid true).

- [x] 1.3
