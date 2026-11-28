## MODIFIED Requirements

### Requirement: Block timeout

The system SHALL bound block execution with a timeout (default 30 s,
per-block override), rolling back and failing the exchange with the typed
Timeout error naming the datasource and elapsed time when it elapses. When a
deadline race could apply (block timeout versus datasource acquire timeout),
the deadline that elapses first wins; on an exact tie the block-timeout error
is reported. Deadlines are compared as absolute instants — not by
outer-timeout polling order. Finalization — rollback or commit — after the
deadline is
bounded by a fixed 5 s finalize grace; finalization that stalls past the
grace leaves Timeout as the primary error with `RollbackUncertain` and
`Detached` as cleanup context. If the body already
failed, the body error is primary and finalization uncertainty is carried in
the outcome, not substituted for it. Named fixtures SHALL cover both deadline
orderings and the tie with a deterministic virtual clock (injected timer):
`transacted_block_deadline_first` (block deadline 30 s, acquire deadline 60 s
→ `Timeout { datasource, elapsed }`), `transacted_acquire_deadline_first`
(acquire deadline 5 s, block deadline 60 s → `PoolExhausted { datasource,
max_connections, waited }`), `transacted_deadline_tie` (both 30 s →
`Timeout` wins), and `transacted_stalled_rollback` (rollback stalls past the
5 s grace → `Timeout` primary, `RollbackUncertain`, `Detached`), and
`transacted_stalled_commit` (successful body, COMMIT stalls past the 5 s
grace under the virtual clock → `CommitUncertain`, connection discard, no
rollback claim — the grace bound, distinct from the backend-termination
fixture); the
`CommitUncertain` backend-termination fixture is exercised in the Docker
suite by
terminating the backend at COMMIT from a server-side trigger
(`pg_terminate_backend` in a deferred trigger), so the client's COMMIT
acknowledgment is lost — distinct from a failure before COMMIT.

The cleanup-carry mechanism is fixed by the mission 640 adjudication
(bd rc-ngk4e; ruled by e_opus, 2026-11-28): when the block's body already
failed and finalization is unacknowledged, the segment reports
`CamelError::WithCleanup` — the primary body error preserved as the source
with classification (`classify()`, `variant_name()`, error-handler
matching) delegating to it, and the cleanup uncertainty (`RollbackUncertain`
on this row; the carry type also admits `CommitUncertain`, which the commit
path reports directly) plus the `Detached` outcome as typed fields — so
programmatic consumers observe the uncertainty through the typed outcome, not
only the log. The segment-tier fixture asserts the outcome through the typed
carry and SHALL NOT scrape logs for it. Limits: no new `TransactionError`
variants (604d); the `PipelineOutcome` shape and the ADR-0024 §3.5
reply-channel adapter are unchanged; the `warn!` log remains as observability
but is no longer the carrier. If the segment's cleanup `rollback()` returns an
error, that error SHALL be present on the reported outcome — as the cleanup
context when a primary error exists, or as the reported error itself when none
does. A session-internal cleanup after a rejected COMMIT is outside this row:
it keeps the typed `CommitFailed` primary per "Cancellation cutoff".

#### Scenario: block exceeding the timeout rolls back

- **GIVEN** a transacted block whose body exceeds the block timeout (injected `pg_sleep`)
- **WHEN** the timeout elapses
- **THEN** the transaction rolls back, the exchange fails with the typed Timeout error naming datasource and elapsed time, and no partial write persists

#### Scenario: stalled cleanup after a failed body carries the uncertainty in the typed outcome

- **GIVEN** a transacted block whose body deadline fires (Timeout primary) and whose cleanup ROLLBACK stalls past the 5 s finalize grace
- **WHEN** the block finalizes
- **THEN** the outcome is the primary Timeout, classified and routed as a Timeout; the cleanup context exposes `RollbackUncertain` naming the datasource and the `Detached` outcome as typed fields on the reported error; and a programmatic consumer reading the outcome sees the uncertainty without parsing logs
