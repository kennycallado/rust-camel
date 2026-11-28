# Proposal: sql-segment-carry

## Why

The frozen `sql-transactions` "Block timeout" requirement says a body failure
stays primary and finalization uncertainty is "carried in the outcome, not
substituted for it". The transacted segment's `(Some(primary), Err(uncertainty))`
cleanup row currently emits a `warn!` and returns the bare primary, so a
programmatic consumer of `PipelineOutcome::Failed` (flattened by ADR-0024 §3.5
to `Result<Exchange, CamelError>`) cannot see the uncertainty. Slice 1 of the
mission-640 adjudication landed `CamelError::WithCleanup { primary, cleanup,
outcome }` on `main` at `8641df9d8`; this change makes the segment use it.

Bd: rc-ngk4e (slice 2 of e_opus ruling B, 2026-11-28).

## What Changes

- Segment: the `(Some(p), Err(u))` rollback-cleanup row reports
  `PipelineOutcome::Failed(p.with_cleanup(u, TransactionOutcome::Detached))`;
  the existing `warn!` stays as observability and stops being the carrier.
- Defensive-entry precondition: no carry is constructed without a primary; the
  `(None, Err(u))` row reports the cleanup error itself.
- Module doc-comment "Cleanup context" updated to describe the typed carry.
- The log-scrape fixture `transacted_stalled_rollback_logs_cleanup_context`
  is replaced by typed-outcome fixtures (no log capture).
- The two `(Some(p), Err(u))` cells of `transacted_fresh_rollback_precedence`
  assert the wrapper, the primary and the cleanup pair through `primary()` /
  `cleanup()`; their helpers stop panicking on the wrapper.
- A per-cell loss guard covers every `(primary, cleanup)` cell of the rollback
  table.
- Delta to `openspec/specs/sql-transactions/` "Block timeout": adds the typed
  carry mechanism paragraph and one scenario; existing requirement text and
  scenarios stay verbatim.

Explicitly excluded: any `camel-api` change (slice 1 landed), new
`TransactionError` variants (604d), any `PipelineOutcome` shape change,
session-tier or PG-lane fixture additions (already typed at the session tier),
new dependencies, and archive.

## Acceptance criteria

- The five prescribed fixtures exist and pass:
  `stalled_block_reports_with_cleanup_carry`,
  `with_cleanup_carries_timeout_primary_and_rollback_uncertain`,
  `cleanup_without_primary_reports_the_error_itself`,
  `every_precedence_cell_keeps_or_carries_its_cleanup`,
  `no_finalization_uncertainty_is_log_only`.
- `transacted_fresh_rollback_precedence` asserts the typed carry in both
  `(Some(p), Err(u))` cells and still passes all other cells unchanged.
- The old log-scrape fixture is deleted (reason recorded in the park) and no
  fixture asserts cleanup context by scraping logs.
- `cargo test -p camel-core --lib`, `cargo test -p camel-component-sql`, the
  declared lanes and `bash scripts/gates-local.sh` exit 0.
- `openspec validate sql-segment-carry --type change --json` passes.

## Risk budget

- `TransactionOutcome::Detached` must be truthful on every reachable cell. The
  defensive `Finalizing`/`Done` session rows return `RollbackUncertain` without
  detaching, but they are unreachable from the segment arm by construction
  (single rollback call, no other phase transition); probe P1 in `design.md`.
  Slot-contention system-broken rows are recorded as a stated limit, unchanged
  from the ruling.
- Classification is untouched: `classify()`, `variant_name()` and handler
  matching already delegate to the primary (slice 1).
- The `warn!` remains for operators; no new log coupling or test log scraping.

Affected crates: `camel-core` (segment and fixtures). `camel-api` and
`camel-component-sql` are consumed, not modified. No new dependency.
