# Design: transacted-buffer-join-truth

## Approach

This is a truth-maintenance change, not a behavior change: the runtime
already joins; the artifacts say otherwise.

Runtime chain, established by mission 644's executable probe against `main`
at `a1cc5ed6f`:

1. `TransactedSegment::run` enters the block session around the body future
   (`crates/camel-core/src/transacted_segment.rs`).
2. The body compiles to `LayeredTo { factory: BufferLayer }` whose inner
   service is `JoinScopeBaked(SqlProducer)`.
3. `tower::buffer::Buffer::call` enqueues the request; its worker calls the
   inner service synchronously and returns the response FUTURE to the caller.
   The synchronous `call` on the worker holds neither task-local. The scope
   helper installs `JOIN_SCOPE` while polling, so the install happens on the
   caller task, not the worker. Invariant: `SqlProducer` must read the two
   cells only inside its returned future; a future change that reads them in
   `call()` would fail closed, and the camel-core probe catches that.
4. The caller's poll runs `SqlProducer`, which reads `JoinScope::current()`
   and `current_block_session()` inside the returned async block; both are
   present and equal, so `run_joined_statement` takes the join branch.
5. `JoinSessionMissing` remains reachable and correct when the polling task
   holds no block session: defence in depth for a layer that genuinely spawns
   the future onto another task. No in-tree layer does.

The spec delta restates the complete requirement: a MODIFIED entry replaces
the canonical requirement block, so every scenario other than the replaced
one is copied verbatim.

## Affected crates

- `openspec/specs/sql-transactions`: delta only; archive is out of scope.
- `crates/camel-core` (`src/lifecycle/adapters/join_scope_baked.rs`): correct
  the test doc, inline comment and assertion message of
  `joined_sql_step_behind_buffer_layer_still_baked`; add the buffered-join
  regression test from the mission-644 probe.
- `crates/components/camel-sql` (`src/producer.rs`): correct the
  `BakedScopeFive` doc, the buffered-test doc, inline comment and assertion
  message, and the `run_joined_statement` guard comment; repurpose the
  misleading test; add the producer-seam "no JoinSessionMissing" pin; rename
  the ordinary missing-session pin.

One additional false premise was found outside the four named sites: the
module doc of `join_scope_baked.rs` says the task-local install happens on the
`Buffer` worker. It happens on the polling caller. Per the mission's scope
rule it is listed in the park and not rewritten in this change.

## Test seams

- `buffered_layer_inside_a_block_joins_the_session` (camel-core): the
  mission-644 probe, renamed. It compiles
  `LayeredTo { factory: BufferLayer }` in a block context and polls it inside
  `BlockSession::enter` on a multi-thread runtime, recording
  `(JoinScope::current(), current_block_session().is_some())` → `[(Some(5), true)]`.
- `buffered_layer_join_does_not_emit_join_session_missing` (camel-sql): the
  real `SqlProducer` behind `tower::buffer::Buffer`, called inside a block
  session of matching scope 5 and datasource `pg`. The noop backend returns
  `TxIoFailure::Lost` at the lazy BEGIN, so the expected result is the typed
  `RollbackUncertain { datasource: "pg" }` — neither `JoinSessionMissing` nor
  `JoinScopeMismatch` — and `producer.pool.get().is_none()`.
- `baked_scope_is_present_without_a_block_session` (camel-sql): repurposes the
  misleading test. Without any `BlockSession`, the buffered call must still
  return the exact `JoinSessionMissing { datasource: "pg" }` (and no pool
  init): a producer that read the scope in `call()` — on the worker, before
  the install — would report `ManagedOutsideBlock` instead. This is the
  missing-session condition, not a hop-induced loss.
- `missing_block_session_still_fails_closed` (camel-sql): the ordinary
  missing-session pin, renamed from
  `joined_step_without_block_session_fails_typed`; direct (unbuffered) call,
  unchanged assertions.

## Architecture boundaries

No public surface changes: no new dependency, no `LayerFactory` /
`ProcessorLayer` method, no loader rejection, no error variant. The
correction stays inside the runtime's existing join handshake (scope baked at
the producer, block session installed by the segment) and the sql component's
existing admission order.

## Alternatives considered

- Load-time rejection of task-hopping layers (the original rc-jrs8u scope):
  rejected. The compiler cannot know a layer's execution kind, the DSL cannot
  author layers, and the target configuration works; the rejection would be a
  false positive.
- Declared layer execution kind: rejected as YAGNI. No in-tree layer spawns
  the inner future, so the API would have no reachable offender.
- Deleting the misleading unit test outright: rejected. Repurposing keeps the
  missing-session pin at the exact seam that used to mis-explain it.

## Probe disposition

Mission 644's probe (`probe-08806650f.patch`) still applies to the same base
and is kept as `buffered_layer_inside_a_block_joins_the_session`, with its
doc comment aligned to the test's new name and role. It is the regression
guard for the task-local contract behind `Buffer`.
