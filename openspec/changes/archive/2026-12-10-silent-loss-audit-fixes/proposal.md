# Proposal: silent-loss-audit-fixes

## Why

Three variants of one defect class (bd `rc-fl5kn`, follow-up from the
mission-689 audit of `rc-u1cak`): a child task's panic is laundered into
success, so work is silently lost while the route reports health.

1. **`tar_splitter.rs` / `zip_splitter.rs`** — the sequential archive parse
   runs on `spawn_blocking` and feeds a bounded `mpsc` via `blocking_send`
   (tar:364, zip:130). The `JoinHandle` is dropped. If the reader panics,
   `tx` drops, the drain sees a clean end-of-stream, and the stream completes
   as if the archive ended early: entries disappear with no error.
2. **`resequencer/mod.rs`** — the actor handle is awaited at :426 with
   `let _ = timeout(5s, handle)` (deadline AND panic `JoinError` discarded);
   the post-driver await at :460-466 checks only deadline expiry, so
   `Ok(Err(JoinError))` from a panic in the user continuation is silently
   ignored.
3. **`aggregator.rs`** — `shutdown_inner` (:562-567) awaits every timeout-task
   `JoinHandle` with `let _ = handle.await`; a panicking timeout task is
   invisible at shutdown. Worse, the timeout task removes its own handle from
   the registry *before* aggregating, so a panic during `aggregate()` leaves
   nothing for shutdown to join.

This violates the project's zero-success / no-silent-loss rule (ADR-0058) and
the `async-lifecycle-correctness` precedent that a shutdown-time panic is
logged at `error!`, never swallowed.

## What Changes

- Splitters: keep the reader `JoinHandle`; after the drain, a `JoinError`
  becomes `CamelError::ProcessorError` naming the archive ("TAR"/"ZIP"),
  never a silent early end. Shared drain helper lives in
  `archive_splitter.rs` (single source for tar+zip). Backpressure and
  cancel-on-drop behaviour unchanged.
- Resequencer: post-driver continuation calls are wrapped in
  `catch_unwind` (split/multicast precedent) — a panic is logged at `error!`
  with the payload, counted via `MetricsCollector::increment_errors`, and the
  shutdown flush drain keeps running; a `JoinError` backstop at the join site
  logs at `error!`. The actor-join site logs a panic at `error!` with the
  payload. Deadline handling unchanged.
- Aggregator: the timeout task's user-code section (bucket removal,
  `aggregate()`, emit) is wrapped in `catch_unwind` — a panic logs at
  `error!` with the bucket key and payload and increments
  `aggregator:timeout_task_panic`, and the task returns normally
  (handle-map ownership, the rearm path, and live-cap accounting are
  untouched). `shutdown_inner` additionally joins keyed handles and reports
  any residual panic at `error!` (cancelled → `warn!`). The 5 s bound is
  unchanged.
- Four deterministic tests (one per site). The resequencer and aggregator
  tests are assertion-red on true `main`; the two archive-splitter tests
  are red per conductor ruling 700 (2026-12-10, option a — see design.md).

Out of scope (audited safe / cancel-only): multicast_segment,
recipient_list, aggregator sweep handle, resequencer/stream.rs,
resequencer/batch.rs, tar_splitter gzip-decode join (:298, already mapped),
wire_tap, streaming_split_segment. No timeout/backpressure/limit/policy
changes. No API changes. Specs: `skip_specs: true` (see design.md).

Affected crates: `camel-processor` only.

## Acceptance criteria

- A panicking archive reader makes the splitter stream yield
  `Err(ProcessorError)` naming the archive, not a truncated success.
- A panicking resequencer user continuation at shutdown is observable
  (`error!` log + error metric); the shutdown flush drain survives it.
- A panicking aggregator timeout task is observable at shutdown.
- All four tests fail before the fix and pass after. The resequencer and
  aggregator tests compile on `main` and are assertion-red there. The two
  archive-splitter tests are red per conductor ruling 700 (2026-12-10,
  option a): compile-failure text at `d8dc279d5` plus assertion-failure
  text at the behaviour-identical extraction commit — recorded verbatim in
  the park under its five binding conditions.
- Gates: `cargo test -p camel-processor`, clippy `-D warnings`,
  `cargo test --workspace --lib`, `bash scripts/gates-local.sh` exit 0.

## Risk budget

Behavior change is strictly failure-path-only: success paths byte-identical
(existing tests must pass unchanged). Accepted risks: the tar/zip regression
tests drive the drain through a supplied reader (no public input can force a
panic in the `tar`/`zip` crates deterministically — see design.md).
Bounded re-bless discipline per conductor policy.

Refs: bd `rc-fl5kn`, ADR-0058, mission 689 audit.
