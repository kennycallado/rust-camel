# Proposal: sql-managed-join

## Why

`transactionMode=Managed` is documented and accepted but unimplemented (bd `rc-qv2iz.7`, epic `rc-qv2iz`, slice 3 of 3). Today a `Managed` endpoint is rejected at endpoint creation, and the only programmatic path that slips through (`SqlEndpoint::new*`, which bypasses validation) silently degrades: producer and consumer log `transactionManager not yet implemented; using Auto mode` and run in Auto — meaning a `Managed` step **auto-commits outside any transaction**. Meanwhile slice 2 (`cc744de79`) landed the `transacted { datasource }` block with an implicit join: *every* `sql:` step on the block datasource inside a block joins the block transaction, with no opt-in. The dangerous workaround the epic was created to remove is therefore still the only "supported" multi-statement story, and the join is implicit rather than deliberate.

## What Changes

- **Join becomes opt-in.** A step joins a transacted block's transaction if and only if it is a `sql:` step on the block datasource with `transactionMode=Managed`. `Auto` stays autonomous everywhere — inside a block it keeps its own auto-commit connection and never joins.
- **`Managed` inside a block joins** the block session (existing `run_joined_statement` path, now reachable through the URI surface).
- **`Managed` outside any block fails at load** with a new typed error naming the offender and pointing at the transacted block, enforced at the three route-level entries (declarative route compile, canonical route lowering, registration seam) through the one walk module; a `Managed` route-source (`from`) URI fails at load too. The endpoint-creation rejection (`SqlEndpointConfig::validate_transaction_mode` and its `create_endpoint` call) is removed.
- **No path warns and continues.** The producer/consumer Auto-fallback warnings are removed; a programmatic `Managed` producer outside a block fails typed, and a `Managed` consumer fails at load (route source) or at start (programmatic backstop) with a named error — blocks wrap pipeline steps, not route sources.
- **Tests rewritten deliberately**: the `managed_stays_rejected_at_load` regression is replaced; join-keyed walk-rejection fixtures and PG route fixtures migrate their URIs to `transactionMode=Managed` (names unchanged); six prescribed tests pin the new contract.
- **Docs stop saying "not implemented"**: config doc comments, endpoint comments, the DSL `uri_param` description, `docs/src/sql-transactions.md`, and `docs/src/components/database.md`.

Affected crates: `camel-api` (two `TransactionError` variants), `camel-core` (bake gate + transacted walk), `camel-dsl` (compile entries, load-rejection fixtures), `camel-component-sql` (producer/consumer/config), `camel-test` (PG suite), `camel-lint` schema via metadata (no code change). Docs under `docs/src`.

## Acceptance criteria

- `Managed` inside a transacted block joins that block's transaction (PG-proven).
- `Managed` outside a block fails at load with the named error pointing at the block; Auto is unaffected everywhere.
- No Auto-fallback warning remains; no path warns and continues.
- Every current rejection site, warning and transaction-mode test is kept, rewritten or deleted with a recorded reason.
- URI-secret redaction is retained in the new error.

## Risk budget

Runtime join plumbing is slice-2-proven (PG probes P1–P6); this slice moves the membership predicate and the rejection surface. Acceptable: fixture churn in the PG suite. Out of bounds: new dependencies, changes to `.opencode/agents/*`, `scripts/xtask/**` (mission 633 owns it), new join-scope semantics beyond the predicate change.
