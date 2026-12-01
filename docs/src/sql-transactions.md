# SQL transactions

The transaction surface is the explicit `transacted` route block. A route names
the datasource and the steps that share one database transaction:

```yaml
- transacted:
    datasource: pg
    steps:
      - to: "sql:update account set balance = balance - 10 where id = 1?datasource=pg&transactionMode=Managed"
      - to: "sql:insert into outbox (id, payload) values (#, #)?datasource=pg&transactionMode=Managed"
```

The scope and the commit point are lexical: they appear in the route text and
are never inferred from exchange completion. The design ruling, the rejected
alternatives, the pool cost, and the at-least-once window are recorded in
[ADR-0101](adr/0101-transacted-block-surface.md).

## Status

The surface, the model, the load validation, the manager registration and the
execution are live. Bundle boot registers one `SqlTransactionManager` per
catalog datasource, so a `transacted` block on a catalog datasource passes the
single load walk, lowers to a running segment at route compile and executes.
Joined SQL steps borrow the block's lent session instead of checking out a
pooled connection of their own. A pre-lowered `RouteDefinition` registered
through `CamelContext::add_route_definition` takes the same walk at the
internal registration seam, before route-add, so its typed rejections —
structural, `ManagerMissing`, dialect and `ManagedOutsideBlock` — surface
there.

Commit classes follow the 604d ruling. A definitive database rejection of
`COMMIT` surfaces as the typed `CommitFailed` error carrying the driver
reason. A connection-level failure with no definitive outcome (FATAL, an
administrative shutdown, a transport loss) surfaces as `CommitUncertain` and
detaches the connection: the block never claims a rollback it did not observe.
`crates/camel-test/tests/sql_transacted_test.rs` pins both paths
(`pg_p1_deferred_fk_violation_at_commit`,
`pg_p2_backend_killed_mid_commit_is_uncertain`).

Beyond the slice-1 rejections listed below, the load walk now rejects, each
typed and naming the offender:

- a joined sql step issuing a transaction-control or implicit-commit
  statement (`TransactionControlSql`);
- a joined sql step whose SQL comes from a runtime source, including a
  `file:` URI path (`RuntimeSqlInJoinedStep`);
- a URL scheme whose transaction semantics cannot be proven
  (`DialectUnprovable`);
- a dialect that does not support joined transactions in v1
  (`UnsupportedJoinDialect`);
- a dynamic routing target inside a block (`DynamicTargetUnprovable`);
- a `transactionMode=Managed` step outside every block
  (`ManagedOutsideBlock`), and a managed sql `from` URI
  (`ManagedUnsupportedOnConsumer`).

## What exists after slice 1 (`sqltrans-portmodel`)

Slice 1 shipped this dark: it compiled and was tested, and it changed no
runtime behavior. The executor slice (bd `rc-ggo3d`) lowered the route model
into the compile seam, so everything listed here is live.

- **Port.** `camel-api` exposes the provider-neutral `TransactionManager` and
  `TransactionSession` traits with typed `TransactionState`,
  `TransactionOutcome` and `TransactionError`, and the
  `CamelError::Transaction` variant. `camel-api` gains no sqlx dependency and
  no row/value model.
- **Registry.** `camel-core` owns a `TransactionManagerRegistry` keyed by
  datasource name. Resolution fails closed: an absent name produces the typed
  `ManagerMissing { datasource }` error, never a default or an auto-commit.
- **Route model.** `transacted { datasource, steps }` is expressible through
  the fluent builder, YAML and the canonical form, with identical lowering.
  Unknown keys inside the block are a load error naming the key, and the
  canonical round trip preserves every field.
- **Load rejections.** Each is fail-closed, typed, and names the offender and
  the datasource:
  - StreamList production anywhere inside a block (unconditional);
  - a parallel split, multicast or wiretap reaching a joined SQL step;
  - an async broker handoff (`kafka`, `jms`, `activemq`, `artemis`, `mqtt`) or
    a `seda:` escape reaching a joined SQL step;
  - a SQL step on a datasource other than the block's, or without a named
    datasource (a bare `sql:` step included);
  - a nested `transacted` block.

The datasource manager's existence is not a parse check: it is decided at
route build by the registry's phase, and a block whose datasource has no
registered manager fails there with `ManagerMissing`. Parse defers that gate.

Blocks are found wherever they are authored: the route body, every
`error_handler.on_exceptions` clause, and `circuit_breaker.fallback`.

`transactionMode=Managed` is join-required. A managed step outside every block
is a typed route-level load error (`ManagedOutsideBlock`) that names the step —
endpoint URI redacted — and requires an enclosing `transacted { datasource }`
block; a managed sql `from` URI is rejected as
`ManagedUnsupportedOnConsumer`. No endpoint-creation rejection remains.

## Slice 2 (`sqltrans-runtime`)

- The transaction begins lazily at the first joined SQL step and commits on a
  clean body exit. An error, a cancellation or an expired block deadline
  before the commit cutoff rolls the whole block back; past the cutoff the
  block finalizes through the 604d path and detaches instead of claiming a
  rollback.
- A `sql:` step joins the transaction only when it carries
  `transactionMode=Managed` and names the block's datasource, sequential splits
  included; `direct:` callees do not inherit the session. An in-block `Auto`
  step stays autonomous: it never joins, checks out its own pooled connection
  and auto-commits each statement, so a block whose sql steps are all `Auto`
  commits nothing as one unit.
- Finalization is bounded: commit/rollback within the grace window, detach on
  an uncertain outcome, and the typed pool-exhaustion, block-timeout and
  `Busy` join errors.
- `camel-sql` implements `TransactionManager` over sqlx, and the Docker
  PostgreSQL suite proves the runtime scenarios.

### Operational note

The block owns this operational surface; the design rationale is in ADR-0101
§d, §f and §g, and the 604c admission ruling for the hygiene `ROLLBACK`.

- **Admission hygiene.** Every checked-out connection gets one `ROLLBACK`
  before the block's `BEGIN`, so a recycled connection never starts inside a
  previous borrower's abandoned transaction. An unacknowledged hygiene
  statement detaches the connection instead of beginning on it.
- **Detach on uncertainty.** A connection whose outcome is uncertain never
  re-enters the pool: finalization detaches it (`DiscardOnDrop`), and dropping
  a session detaches through the same guard without issuing SQL.
- **Timeouts.** The block deadline defaults to 30 s from entry
  (`DEFAULT_BLOCK_TIMEOUT`) with a 5 s finalize grace for `COMMIT` and
  `ROLLBACK`; the Rust seam `TransactedSegment::with_block_timeout` overrides
  it per block. Connection acquisition is bounded by the datasource
  `acquire_timeout` and surfaces the typed `PoolExhausted` error naming the
  datasource, `max_connections` and the time waited.
- **Restart on upgrade.** sqlx statement caches are per connection and do not
  survive a process exit. Restart the process on upgrade; do not hot-patch a
  running one.
- **PgBouncer.** Session mode must keep its default
  `server_reset_query = DISCARD ALL`, so a returned connection carries no
  prepared statement, transaction state or `SET LOCAL` residue into the next
  borrower. Transaction-pooling mode is not supported for blocks.

## Slice 3 (`sqltrans-modes`)

- `transactionMode=Managed` is join-required: a `Managed` step outside a block
  is a typed load error (`ManagedOutsideBlock`), and the endpoint-creation
  rejection was removed.
- `Auto` stays autonomous, inside a block included: it never joins, and a block
  whose sql steps are all `Auto` commits nothing as one unit — each statement
  auto-commits on its own connection.
- A managed sql route source (`from`) is rejected at load
  (`ManagedUnsupportedOnConsumer`): a block wraps pipeline steps, not route
  sources.
- The `txnreject` tests were rewritten to the new contract; URI-secret
  redaction was retained.

## PostgreSQL-only in v1

Joined steps are probed for their dialect. PostgreSQL is supported; SQLite,
MySQL and any dialect whose transaction-ending behavior cannot be proven from
configuration are rejected at load. Standalone MySQL, SQLite and manual
transaction usage outside blocks is unchanged.

## At-least-once window

Place the block inside the `idempotent_consumer` body. A rollback then fails
the exchange and key disposition follows
[ADR-0099](adr/0099-idempotent-reservation-semantics.md). The window between
a successful DB commit and the idempotent-key confirmation is an inherent
at-least-once window: outbox rows must carry a unique message id, and the relay
or downstream must deduplicate on it. Exactly-once delivery is not claimed.
