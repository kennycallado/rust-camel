# Design: sql-segment-carry

## Approach

Slice 1 added the typed carrier; this change is the consumer. The transacted
segment's rollback-cleanup match (`crates/camel-core/src/transacted_segment.rs`,
the `match (primary, r)` block) already has a per-cell comment table straight
from 604d. Only the `(Some(p), Err(u))` cell changes behavior: it now returns
`PipelineOutcome::Failed(p.with_cleanup(u, TransactionOutcome::Detached))`
instead of logging and returning `p`. Every other cell is unchanged; the
precedence table's fixtures gain assertions that pin each cell so a future
dropped cleanup fails a test.

The `warn!` at the same arm stays. It is observability, not the carrier: the
typed outcome is authoritative and the fixture no longer scrapes logs.

## Probes run in design

Conclusions are durable; line numbers were verified on the dispatch base
(`049ffd882`) and are recorded with the content they anchor.

- **P1 — can a defensive `Finalizing`/`Done` rollback entry reach the
  `(Some(p), Err(u))` arm?** No, by construction.
  - The session's rollback contract (`crates/camel-api/src/transaction.rs:547-557`)
    says a defensive `Finalizing`/`Done` entry returns `RollbackUncertain`
    without detaching; its implementation is
    `crates/components/camel-sql/src/session.rs:880-963` (defensive arm
    `:951-961`).
  - `TxPhase::CommitInFlight` / `RollbackInFlight` / `Done` are entered only
    inside `commit_inner` (`session.rs:794-874`) and `rollback_inner`
    (`:880-963`). Joined steps call neither; `begin_locked` (`:693-745`) only
    moves `Clean → BeginPending → Open | Detached`; lent statement runs never
    store a finalizing phase.
  - The segment calls `commit()` only on the R7 success path, which returns
    early through `map_commit`, and calls `rollback()` exactly once otherwise
    (`transacted_segment.rs:347-368`). Therefore the single rollback call can
    only observe `Clean`/`BeginPending`/`Open`/`Detached`; each of those
    returning `Err(RollbackUncertain)` has detached (or was already detached),
    so `TransactionOutcome::Detached` is truthful on every reachable cell.
  - This is by construction for in-tree callers. The remaining path is the
    public `BlockSession::session()` handle (`camel-api/src/transaction/join.rs:99-104`):
    its documented contract is that a joined caller "must not finalize it". A
    body that breaks that contract could leave the session `Done`/`Finalizing`
    before the segment's `rollback()`, making the defensive row reachable and
    the `Detached` payload untrue. That is out of contract and is recorded as a
    stated limit below.
  - Stated limit: the system-broken `try_lock` rows (`session.rs:890-923`)
    return `RollbackUncertain` without a fresh detach. They are unreachable
    from a correct owner (finalization happens after the body future — and its
    lend guards — are dropped); this is the same limit the ruling and 604d
    accept.

- **P2 — does the carry's classification work for the assertions the fixtures
  make?** Yes. `classify()`/`variant_name()` delegate to `primary()`
  (`crates/camel-api/src/error.rs:638,685` after slice 1), and `primary()` skips
  every wrapper (`:712-718`). The fixtures compare the wrapper's
  `classify()`/`variant_name()` with the bare primary's, and assert `primary()`
  itself is the `Transaction(Timeout)`/`ProcessorError` value.

- **P3 — are there other segment paths that map a `(primary, cleanup)` pair?**
  No. `map_commit` (`transacted_segment.rs:485-518`) has no primary (commit
  errors are the report itself), and the rollback match is the only pair table.
  The per-cell loss guard therefore covers the whole segment mapping. The
  session's commit-cleanup `warn!` (`camel-sql/src/session.rs:863-868`) reports
  `CommitFailed` as the error itself — correct, no primary exists there. Only
  `RollbackUncertain` reaches the carry row; `CommitUncertain` is admitted by
  the carrier type but reported directly by the commit path.

- **P4 — is the log-capture fixture the only user of `log_capture` in this
  module?** Yes. `transacted_segment.rs:532` imports it and `:1182`/`:1190` are
  its only uses; the `ensure_global_tracing_default` helper (`:549-554`) exists
  only to guard that fixture. Deleting the fixture may delete both. `camel-core`
  still uses `tracing_subscriber` elsewhere
  (`cache/disk_offload_tests.rs`, `cache/redb.rs`), so no dependency change.

- **P6 — can the carry appear in out-of-crate fixtures that match bare
  `CamelError::Transaction`?** No fixture reaches a `(Some, Err)` row today.
  - `crates/camel-test/tests/sql_deadline_ordering.rs:196-200` (`tx_error_of`)
    unwraps `Failed(CamelError::Transaction(e))`; its cases are deadline/acquire
    outcomes whose rollback is acknowledged (the `(Some, Err)` row is not
    exercised).
  - `crates/camel-test/tests/sql_transacted_test.rs` bare `Transaction` matches
    are commit-side outcomes (`CommitFailed`, `CommitUncertain`, `SessionAborted`,
    `Busy`, `PoolExhausted`) and clean rollback paths; the suite holds no
    stalled-rollback fixture (ruler errata F4c).
  - The only other `TransactedSegment` construction is the compiler
    (`lifecycle/adapters/step_compilers/transacted.rs:87`). Compile-check with
    `cargo test -p camel-test --features integration-tests --no-run`.

- **P5 — line anchors re-verified before editing** (design anchor → today):

  | Preserved anchor | Today (base `049ffd882`) |
  | --- | --- |
  | module doc "no `with_cleanup` field" (design lines 48-53) | `transacted_segment.rs:48-53` |
  | cleanup match arm + `warn!` (design 384-395) | `transacted_segment.rs:384-395` |
  | `tx_err` helper (design :846) | `transacted_segment.rs:846-851` |
  | `assert_failed_processor` (design :879) | `transacted_segment.rs:879-884` |
  | precedence cells (design :946-955, :972-981) | `transacted_segment.rs:946-955`, `:972-981` |
  | no-primary arrangement (design :987) | `transacted_segment.rs:987-1004` |
  | log-scrape fixture (design :1181) | `transacted_segment.rs:1174-1206` |
  | stale fixture claim (design 1178-1179) | `transacted_segment.rs:1177-1179` |
  | rollback total contract (design :549-556) | `camel-api/src/transaction.rs:547-557` |
  | session fixture `transacted_stalled_rollback` (design :2028) | `camel-sql/src/session.rs:2028` |

## Mechanism and its stated limits (for the canonical spec)

- Mechanism: the segment's `(Some(primary), Err(uncertainty))` cleanup row
  reports `CamelError::WithCleanup { primary, cleanup, outcome }` — the primary
  preserved as the `#[source]` with classification delegating to it; the
  cleanup uncertainty (`RollbackUncertain`/`CommitUncertain`) and the `Detached`
  outcome as typed fields.
- Limits: no new `TransactionError` variants (604d); `PipelineOutcome` shape
  and the ADR-0024 §3.5 adapter unchanged; the `warn!` remains as observability
  but is no longer the carrier; if the segment's cleanup `rollback()` returns
  an error it is present on the reported outcome — as the cleanup context when
  a primary exists, or as the reported error itself when none does. A
  session-internal cleanup after a rejected COMMIT stays `CommitFailed` per
  "Cancellation cutoff". The `Detached` claim is truthful for every reachable
  row (P1); a body that finalizes the session through the public
  `BlockSession::session()` handle breaks the join contract and is out of
  scope.

## Test design

| Prescribed fixture | Cell | Assertions |
| --- | --- | --- |
| `stalled_block_reports_with_cleanup_carry` | `(Some(p), Err(u))` with a body `ProcessorError` primary, `Active`/`committed()`/`uncertain()` | outcome is `Failed(WithCleanup)`; `primary()` is the body `ProcessorError("body failed")`; `cleanup()` is `(RollbackUncertain{pg}, Detached)`; calls are exactly `["rollback"]` |
| `with_cleanup_carries_timeout_primary_and_rollback_uncertain` | `(Some(p), Err(u))` with the 30 ms deadline `Timeout` primary | `primary()` is `Transaction(Timeout{pg, elapsed>=30})`; `cleanup()` is `(RollbackUncertain{pg}, Detached)`; `classify()`/`variant_name()` equal the bare primary's; calls are `["rollback"]` |
| `cleanup_without_primary_reports_the_error_itself` | `(None, Err(u))` (`Fresh`, flag clear, body `Complete("ok")`) | reported error is `Transaction(RollbackUncertain{pg})` and `cleanup()` is `None` — the carry is never built without a primary |
| `every_precedence_cell_keeps_or_carries_its_cleanup` | all rollback-table cells, plus the extra `(Some, Err)` primary shapes | `(Some, Err)` → carry with the scripted pair for: deadline `Timeout`, body `ProcessorError`, cancellation `ConsumerStopping` (pre-cancelled token), `AbortedByHandledError` (rollback-only flag), and the R6-cutoff `ConsumerStopping` (`BodyScript::CancelThenComplete` cancels after the body resolves Ok, `Active` session); `(None, Err)` → error itself, no carry; every `Ok` cell → no carry (and the expected primary/success). The R6-cutoff `Timeout` primary is built by the same `timeout_error` call as the deadline primary, so the deadline cell covers it; a zero block bound would resolve the body race as `BodyEnd::Deadline` instead (`transacted_segment.rs:262-299`, fixture `transacted_deadline_tie_selects_timeout` at `:1121-1137`) |
| `no_finalization_uncertainty_is_log_only` | stalled `(Some, Err(u))` without any log capture | `PipelineOutcome::Failed(e)` and `e.cleanup().is_some()` — visibility does not depend on logs; no `log_capture` import |

The existing `transacted_fresh_rollback_precedence` keeps all cells; its two
`(Some, Err)` cells gain carry assertions and its helpers route through
`primary()`, so the wrapper cannot panic the table again. The old
`transacted_stalled_rollback_logs_cleanup_context` is deleted (one-line reason
in the park: superseded by the typed-outcome fixtures; the `warn!` callsite
stays).

## Affected crates

- `camel-core`: the segment arm, module doc, precedence table cells and
  fixtures, the replacement fixtures and the loss guard.
- `camel-api` / `camel-component-sql`: consumed only. The session tier already
  reports the typed uncertainty; its fixtures are unchanged (the frozen
  `transacted_stalled_rollback` stays at `camel-sql/src/session.rs:2028`).

Churn stays inside one crate's segment module plus the delta spec, so the size
check (no changes beyond `camel-sql`/`camel-core`, and here not even
`camel-sql`) passes without a split.

## Architecture boundaries

The change consumes the `camel-api` port; `camel-core` still never names
`camel-sql`. No new public shape is introduced (slice 1 owns it), no
`PipelineOutcome` variant is added, and no consumer outside `camel-core` sees a
behavior change beyond the richer error payload at the segment outcome.

## Alternatives considered

- **Keep the log-scrape assertion.** Rejected: the requirement says "carried in
  the outcome"; the ruling already rejected a side-channel carrier, and the
  fixture would pin log prose that rots.
- **Derive `outcome` from the session after the error.** `TransactionSession`
  exposes `state()`, and there is no non-`Detached` uncertainty outcome to
  express a defensive entry; probe P1 proves those rows are unreachable, so the
  ruling's fixed `Detached` stays and the limit is documented instead.
- **Add a `failed()` accessor to `PipelineOutcome`.** Forbidden by the ruler
  errata (F4b); fixtures pattern-match `PipelineOutcome::Failed(e)`.
