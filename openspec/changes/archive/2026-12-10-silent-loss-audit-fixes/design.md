# Design: silent-loss-audit-fixes

## Spec impact — skip_specs: true

Checked (2026-12-10, worktree @ d8dc279d5):

- `openspec/specs/eip-splitter/spec.md` — only body-typing requirements
  (`TypeConversionFailed` for non-stream bodies). Nothing states drain
  end-of-stream semantics, reader-death, or panic treatment. It does NOT
  mandate the silent truncation; it is simply silent on it.
- `openspec/specs/async-lifecycle-correctness/spec.md` — pins non-silent
  panic handling for OTHER components (health server: panic logged at
  `error!`; master delegate: drains on all exit paths). Nothing covers the
  resequencer/aggregator joins, and nothing mandates the silent discards
  being fixed here.
- `openspec/specs/eip-aggregator/spec.md` — sweep lifecycle + D-A2/A3/A4
  divergence pins. Nothing about timeout-task panic visibility at shutdown.
- `openspec/specs/segment-outcome-composition/spec.md` — split/multicast
  zero-success `Failed` pins (rc-u1cak). Nothing about streaming archive
  drains.

Also checked `openspec/specs/tar-splitter/spec.md`: it pins stream-split
FORMAT SELECTION only ("constructs the TAR splitter without changing ZIP
selection or semantics", spec.md:8-16). It does not prescribe end-of-stream
semantics on reader death, so it neither states nor forbids the silent
truncation being fixed.

No spec states the current silent behaviour, so per the mission order
`skip_specs: true` is set in `.openspec.yaml`. No requirement moves.

## Approach

One defect class, three sites, one crate. All fixes are failure-path-only;
success paths are byte-identical.

### Site 1 — archive splitters (tar:364, zip:130)

Extract a shared drain into `archive_splitter.rs` (the designated shared home
for tar/zip archive helpers — it already hosts path validation and duplicate
policy so the two formats cannot drift):

```rust
pub(crate) fn archive_reader_stream<T, F>(
    rx: mpsc::Receiver<Result<T, CamelError>>,
    reader_join: tokio::task::JoinHandle<()>,
    archive_kind: &'static str,
    to_exchange: F,
) -> Pin<Box<dyn Stream<Item = Result<Exchange, CamelError>> + Send>>
```

It drains `rx`, maps items through `to_exchange`, and — after the channel
closes — awaits `reader_join`. Any `JoinError` means the archive did NOT end:
yield `Err(CamelError::ProcessorError(...))` naming the archive kind. Guard
payload extraction with `is_panic()` (never `into_panic()` unguarded — a
cancelled `JoinError` would panic on `into_panic`); panic → detail from the
payload, cancelled → "reader task was cancelled" detail. Either way the
stream must NOT look like a clean end-of-archive. After extraction,
`std::mem::forget` the payload per the split_segment.rs:335 / multicast
discipline (avoid a second panic from the payload's `Drop` outside
`catch_unwind`). This disposal rule applies to EVERY new panic handler in
this change (archive join, resequencer continuation catch, resequencer join
backstops, aggregator catch/join): extract the message, then forget the
payload box.

Call sites: `tar_entry_stream` passes the existing inline closure unchanged
and a new `pub(crate) fn tar_entry_to_exchange` (the current `Ok`-arm body,
lines 517-566, moved verbatim); `split_zip_bytes` likewise with
`zip_entry_to_exchange` (lines 310-330+).

Preserved invariants:
- Backpressure: the bounded channel and `blocking_send` are untouched.
- Cancel-on-drop: dropping the stream drops `rx`; `blocking_send` fails; the
  blocking task exits. The post-drain join only runs if the drain finishes;
  a dropped `JoinHandle` detaches (tokio never aborts `spawn_blocking`),
  so nothing regresses.
- No double error: the reader's own error items still surface exactly once
  via the drain; the reader returns normally after sending them, so the join
  is `Ok` on that path.

### Site 2 — resequencer shutdown joins (mod.rs :426, :460-466)

- **Post-driver (runs user code) — decision: contain per exchange and make
  it observable.** The unwind boundary must cover the INVOCATION, not just
  the polling (tower evaluates `call` when the future is constructed):
  ```rust
  let outcome = AssertUnwindSafe(async move { proc.call(ex).await })
      .catch_unwind()
      .await;
  ```
  (imports `futures::FutureExt` + `std::panic::AssertUnwindSafe`,
  split_segment precedent; the async block defers `proc.call(ex)` into the
  caught region, so a synchronous panic in user `call()` is caught too).
  On `Ok(Ok(_))` → nothing; on `Ok(Err(e))` → the existing warn arm
  (ADR-0012/ADR-0029 I7, unchanged); on caught panic → `error!` log with
  the payload, `MetricsCollector::increment_errors(route_id,
  "resequencer:post_continuation_panic")` when metrics are installed,
  `mem::forget(payload)`, and the loop CONTINUES — the remaining
  shutdown-flush exchanges still drain (letting the whole task die would
  silently drop them: the very defect class under repair). Rationale for
  not returning an error to a caller: the post-ack continuation is
  fire-and-forget best-effort (ADR-0012, ADR-0029 I7 — its ordinary `Err`
  is logged at `warn!` today); there is no downstream result channel, so
  the strongest available surface is the `error!` log + metric. A
  `JoinError` backstop at the join site covers panics outside the
  per-exchange region: match `Ok(Ok(_))` (success — `proc.call` returns
  `Result<Exchange, CamelError>`, so the caught future's success arm is
  `Ok(Ok(_))`), `Ok(Err(e))` → the existing warn arm, `Err(payload)` →
  panic handling. At the join itself: `Ok(Err(join_err))` with
  `is_panic()` → `error!` with payload (`try_into_panic`/downcast →
  `mem::forget`); a cancelled `JoinError` keeps its current treatment
  (silent), and deadline expiry keeps its current `warn!` (:461-466).
- **Actor handle — decision: `error!` log with payload.** The actor has
  already emitted its results downstream; nothing can consume a returned
  error at this point. On `Ok(Err(join_err))` where `is_panic()`: `error!`
  log with the payload (`try_into_panic` → downcast → `mem::forget`). Deadline
  expiry keeps its exact current treatment (`let _ =` at :426), per the
  order ("deadline expiry keeps its current treatment").

### Site 3 — aggregator timeout-task panics (aggregator.rs :562-567, :1155-1211)

- **In-task containment (ownership-safe; supersedes the handle-removal
  reorder after spec-bless round 1).** Wrap the user-code section of the
  timeout task — bucket removal, `aggregate()`, emit — in
  `AssertUnwindSafe(async { ... }).catch_unwind()`. A caught panic logs at
  `error!` with the bucket key + payload (`mem::forget` after extraction)
  and increments
  `MetricsCollector::increment_errors(label, "aggregator:timeout_task_panic")`
  when `queue_metrics` is installed; the task then returns normally. The
  reporting happens at panic time on the timeout task itself — it is
  observable whenever the panic occurs; nothing promises it completes
  before `shutdown_inner` returns, and shutdown does not aggregate it.
  Rationale: the alternative (leaving the handle registered for shutdown to
  join by moving the self-removal after emit) creates an ownership race —
  timeout A removes its token before user code, a new exchange can install
  timeout B under the same key, and A's late unconditional `remove(key)`
  would drop B's registered handle (making B's panic invisible and leaking
  B's handle). It would also leave panicked-task handles consuming the
  `max_timeout_tasks` live-cap accounting (:849-853). In-task containment
  changes none of that: the self-removal stays exactly where it is today
  (:1170-1175), map semantics, rearm path (:861-895) and live-cap
  accounting are untouched.
- **shutdown_inner backstop**: drain `(key, handle)` pairs (keep keys).
  Inside the existing outer `timeout(5s, ...)` block (bound unchanged,
  `Err(_elapsed)` treatment unchanged), EACH handle's join result is
  matched separately: `Ok(())` → nothing; `Ok(Err(e))` with `is_panic()` →
  `error!` log with bucket key + payload (`try_into_panic` → `mem::forget`)
  + the same `aggregator:timeout_task_panic` increment; `Ok(Err(_))`
  cancelled → `warn!` log, defensive only (the rearm path removes the old
  handle BEFORE aborting it at :871-874, so rearm never delivers a
  cancelled handle to shutdown; this arm guards other abort sources).
  This backstop covers panics in task sections outside the caught region,
  where the handle is still registered.

### Tests (deterministic; all bounded waits wrapped in `timeout` at call site)

1. `tar_reader_panic_yields_error_not_clean_end` and
   `zip_reader_panic_yields_error_not_clean_end` (in `archive_splitter.rs`
   tests): a real `spawn_blocking` reader sends one genuine entry, waits on
   a oneshot gate from the test, then `panic!`s. Assert: first item is
   `Ok`, then `Err` whose message names the archive kind ("TAR"/"ZIP") and
   the panic, and the stream does NOT end cleanly after the entry.
   End-to-end note: `StreamingSplitSegment` fails the step when it CONSUMES
   a stream item `Err` (streaming_split_segment.rs:93-125 maps it to
   `PipelineOutcome::Failed`; intentional `Stopped` keeps precedence), so
   the splitter yielding the error item makes the step fail — the exchange
   never completes as truncated.
   - Red-on-main evidence plan (spec-bless rounds 0-1, finding 3): the
     `tar`/`zip` crates return `io::Result` for malformed input (every
     error path in the production closures is handled), so no public input
     deterministically forces a reader panic — the mission order's test
     description supplies "a reader that panics", i.e. an injected reader,
     which cannot exist on `main`. Therefore the archive tests CANNOT be
     assertion-red on true `main`, and no self-granted approval is claimed.
     Recorded, separately:
     (a) compile-failure text at true `main`;
     (b) assertion-failure text at the behaviour-identical extraction
     commit (pure code move; verified by diff review + existing suite
     green), which is behaviourally `main`.
     Conductor approval: **GRANTED 2026-12-10, option (a)** (ruling
     `.opencode/fleet/inbox/reference/ruling-700-red-evidence-2026-12-10.md`,
     recorded verbatim): for the two archive-splitter tests only
     (`tar_reader_panic_yields_error_not_clean_end`,
     `zip_reader_panic_yields_error_not_clean_end`), the red evidence is
     (i) compile-failure text at true main `d8dc279d5` (test file applied
     alone: the seam helper does not exist), and (ii) assertion-failure
     text at the behaviour-identical extraction commit — the commit that
     moves the parse/drain body into `archive_reader_stream` without
     adding the `JoinError` handling. Rationale: no public input can
     deterministically panic the tar 0.4.46 / zip 9.9.0 read path (mission
     probe, accepted by the expert across three rounds); a test whose
     defect cannot be reached from the public surface is still a valid
     regression guard if the code it exercises is the production code path
     and the pre-fix version of that path demonstrably fails the test. The
     extraction commit is behaviour-identical, so a red there is the
     closest honest equivalent to a red on main. Binding conditions (any
     breach voids the approval — stop and park again):
     1. The extraction commit is a pure code move (public API, entry
        ordering, backpressure, cancel-on-drop unchanged); the existing
        `camel-processor` suite must be green on it, and that run
        recorded.
     2. Red evidence recorded as three distinct park fields: the
        compile-error text at `d8dc279d5`, the full assertion-failure text
        at the extraction commit, and that commit's sha — literal text,
        not prose summaries.
     3. Positive control: a test that a well-formed archive still streams
        every entry and ends `Ok`, green on the extraction commit (proves
        the seam did not change happy-path behaviour) and green after the
        fix.
     4. Separation: the extraction commit and the fix commit are separate
        commits, each named in the park, so the reviewer reads the seam
        diff alone.
     5. Scope: this carve-out covers the two archive tests only. The
        resequencer and aggregator tests compile on true main and are
        assertion-red there — that evidence must not be relaxed to the
        extraction-commit standard.
     Bless round 3 is the last allowed dispatch for this gate; failure
     parks `blocked: blessing-loop`.
2. `panicking_post_continuation_is_observable_at_shutdown`
   (resequencer/mod.rs tests): a test policy whose `flush()` returns TWO
   exchanges; the continuation panics on the first (inside the caught
   region, synchronous in `call`) and passes the second through to a
   capture channel. `ResequencerService::with_config` with a recording
   `MetricsCollector`. After `shutdown(RouteStop)` assert: exactly one
   `increment_errors` with kind `resequencer:post_continuation_panic`,
   the second exchange IS delivered within a bounded wait, and shutdown
   returns `Ok`. Compiles on `main`; red there at assertion level (counter
   stays 0 AND the second exchange is never delivered — the dead post-driver
   drops the flush remainder).
3. `panicking_timeout_task_is_observable_at_shutdown` (aggregator.rs
   tests): `AggregationStrategy::Custom` with a panicking `AggregationFn`;
   TWO same-key exchanges are fed before the timeout fires (fold uses the
   first exchange as accumulator, so a single exchange would never invoke
   the function — aggregator.rs:1249-1254). Completion timeout ~50ms under
   `#[tokio::test(start_paused = true)]` (house pattern, :1856) + bounded
   poll of the recorder. After the caught panic, assert metric kind
   `aggregator:timeout_task_panic` recorded, and `shutdown_inner()`
   completes. Compiles on `main`; red there (counter stays 0 — on `main`
   the panic kills the task silently).

## Affected crates

- `camel-processor`: archive_splitter.rs (new drain helper), tar_splitter.rs,
  zip_splitter.rs, resequencer/mod.rs, aggregator.rs (+ their test modules).

## Architecture boundaries

Component-exec layer only (`camel-processor` EIP implementations). No
camel-api surface change (`MetricsCollector::increment_errors` already
exists), no camel-core/runtime/DSL changes, no data/control-plane movement.
ADRs referenced: ADR-0058 (zero-success, panic = failed, never silent),
ADR-0012/ADR-0029 (post-ack best-effort logging policy),
ADR-0091 (style norms for new code).

## Alternatives considered

- **Return `Err` from resequencer `shutdown()`** for the post-driver panic —
  rejected: `StepLifecycle::shutdown` returning an error would fail the
  route-stop drain for a best-effort post-ack continuation and change the
  lifecycle contract for all callers; log+metric matches the established
  health-server precedent.
- **Abort/replace the 5 s bounds** — forbidden by the order; untouched.
- **Per-splitter duplicated join code** — rejected (`lint-single-source`
  spirit; archive_splitter.rs exists precisely to prevent tar/zip drift).
- **Public-input-forced reader panic in tests** — rejected above.
- **Move the timeout-task handle self-removal after emit** (leave the
  handle registered so shutdown joins the panic) — rejected after
  spec-bless round 1: it creates a key-reuse ownership race (a later
  timeout B registered under the same key can have its handle removed by
  the panicking task A's late unconditional `remove(key)`) and distorts
  the `max_timeout_tasks` live-cap accounting. In-task `catch_unwind` +
  keyed join backstop achieves the observability without touching map
  ownership.
