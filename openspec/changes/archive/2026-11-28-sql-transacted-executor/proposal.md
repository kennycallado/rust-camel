# Proposal: sql-transacted-executor

## Why

`BuilderStep::Transacted` never lowers to a running segment: the step compiler's
dark gate (`camel-core` `StepCompilerRegistry::compile_step`) fails closed with
`TransactionError::JoinSessionMissing`, so any route carrying a `transacted`
block cannot start. The transacted runtime landed on 2026-11-22
(`SqlTxSession`, `TransactedSegment`, the join module, bundle-boot manager
registration) but is wired dark. This is the slice that makes the block usable;
without it the outbox cannot be authored as a route and ADR-0101's chosen
surface is unusable. bd `rc-ggo3d` (p1).

## What Changes

- The executor lowers `BuilderStep::Transacted` to a running `TransactedSegment`
  on both lowering paths (declarative and canonical share one compile seam),
  with a load-baked `JOIN_SCOPE` and the `camel-component-sql` producer joining the
  block's lent session instead of auto-committing on a fresh pool connection.
- The `JoinSessionMissing` route-add backstop is removed deliberately (the
  canonical spec reserves the removal for exactly this slice).
- The eleven prescribed route-level PostgreSQL fixtures become real: P1–P6 frozen
  as tests plus the five route-level end-to-end cases (commit, total rollback,
  commit-uncertain fatal, JOIN_SCOPE baking, producer-session borrowing) per
  the 604d ruling and the probe digest.
- ADR-0101 is restored to its unsoftened form; the sql/transacted docs and
  CONTEXT-MAP no longer describe the block as dark/unwired.
- `AGENTS.md ## COMPONENT LANES` already declares the `sql_transacted_test`
  docker row and the camel-core/camel-component-sql trigger rows — verify the
  lane sweep stays green, add no rows.

Out of scope (unchanged): S3 `transactionMode` semantics (`Managed` join
rework), no new port surface, no new dependencies, no XA/per-exchange
transactions, no change to the testcontainers default path.

## Acceptance criteria

- A route with a `transacted` block loads and runs end to end (commit and
  rollback paths) against PostgreSQL.
- Commit failure semantics per the 604d ruling: definitive database rejection
  → typed `CommitFailed`; connection-fatal with no definitive outcome →
  `CommitUncertain` + discard-on-drop, never a rollback claim.
- The eleven prescribed fixtures pass with `SQLTRANS_PG_URL` set against the
  host-network container; the failing-first route test is committed before the
  implementation that makes it pass.
- `bash scripts/gates-local.sh`, the clippy registry, the PG lane, and
  `gates-lanes-test.sh` exit 0.

## Risk budget

Runtime behavior of every non-transacted route is untouched (the only compile
seam change is behind `BuilderStep::Transacted`, which previously could not
compile at all). Dialect limits stay PostgreSQL-only in v1. If the
host-network container cannot start, the mission parks `blocked: docker`
rather than deferring to CI silently.

Affected crates: `camel-core` (compile seam, scope baking),
`camel-component-sql` (producer join/lending), `camel-test` (fixtures),
docs/`AGENTS.md` (docs; lane rows verified, none added). bd: `rc-ggo3d`.
