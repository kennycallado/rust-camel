# Design: sql-transacted-executor

The archived design (`openspec/changes/archive/2026-11-22-sqltrans-exec/design.md`) is normative and binding: lowering,
scope semantics, producer-session lending and rollback classes live there
(604c §A/§B and the 604d option-ii ruling). This document records only what
it leaves open: the exact lowering seam, the lexical scope baking, the
producer lending seam, and the error mapping. The scope-baking seam reflects
the round-1 spec-bless finding: membership is baked per joined sql step at
load, never per task.

## Approach

### 1. Lowering seam (replaces the dark gate)

`StepCompilerRegistry::compile_step` today intercepts `BuilderStep::Transacted` and returns
`Err(Transaction(JoinSessionMissing))`. The executor replaces that gate with a real
lowering in a new camel-core step compiler arm:

1. Resolve the manager: `CompilationContext` gains a `transaction_managers` field
   (`&TransactionManagerRegistry`), threaded from `RuntimeBus::transaction_registry()`
   through `route_controller` → `RouteCompilerExt` → `resolve_steps`.
   Resolution uses the existing `resolve_transaction_manager` (fail-closed,
   typed `ManagerMissing` — a datasource outside the catalog still fails at
   load). The registration-seam walk (rc-ltfyp, landed) runs unchanged
   BEFORE compilation, so per-arm rejections still precede manager
   resolution.
2. Compile children: `ctx.compile_children_segments(steps, registry)` →
   `compose_outcome_segment` → the block body `OutcomeSegment`.
3. Bake the scope (section 2) and build the segment:
   `TransactedSegment::new(datasource, manager, body)` plus a new
   `with_baked_scope(JoinScope)` that routes `run` through
   `run_with_scope` (the archived design reserves this executor seam).
   The scope id comes from a process-global atomic counter, ONE per compiled
   block, stable across executions (task-locals are per-task, so id reuse
   across concurrent runs cannot cross-see; nested blocks get distinct ids at
   load; parallel splits inside a block are load-rejected so one task never
   hosts two live joins).
4. Return `CompiledStep::Segment { segment: OutcomeSegment::new(Box::new(segment)), .. }`
   — `TransactedSegment` already implements `OutcomePipeline`.

### 2. Scope baking is LEXICAL (round-1 spec-bless finding)

Canonical "Join semantics": membership "is the lexically baked scope, not
task or exchange membership". Installing `JoinScope` task-locals
around whole child pipelines is therefore wrong: the walk admits
`BuilderStep::Layered`/`LayeredTo` inside a block (`transacted_walk.rs:343`,
`:785`), and the documented layer pattern `tower::buffer::Buffer` runs the
inner service on its own worker task — a task-local would not survive the
hop and the step would silently auto-commit. The baking is per joined sql
step at load:

1. `CompilationContext` carries
   `transacted_block: Option<(String, JoinScope)>` (datasource,
   scope). The transacted compiler compiles its children under the derived
   context with `Some(...)`.
2. The producer-resolution sites for `To`, `LayeredTo`, and `Enrich` compare
   the step URI with the block context (the same joined-step predicate the
   walk applies). A joined step's producer is wrapped AT THE PRODUCER, INSIDE
   any layer: a new `JoinScopeBaked` decorator installs `JoinScope`
   immediately around the producer call, so it lands on whichever task polls
   the producer — even across a Buffer hop. The wrap set is complete: it
   equals the walk's joined-step URI set minus `WireTap` (rejected at load,
   `WireTapInBlock`) and `PollEnrich` (`camel-component-sql` exposes no
   polling consumer, so load fails `EndpointCreationFailed`); children
   inherit the block context transitively through `compile_children`.
3. `direct:` callees are separate route compilations (no block context) and
   are never wrapped: they take the pool path (canonical "direct callee does
   not inherit the session").
4. Worker-task hops inside a block FAIL CLOSED at runtime, typed: the
   wrapper installs the baked scope, `current_block_session`() finds no session
   on the buffer's task → `JoinSessionMissing` (never auto-commit, zero writes). A
   load-time rejection of buffered layers inside blocks is a future slice,
   bd `rc-jrs8u`. The segment still installs `BLOCK_SESSION` for the body
   task — on the body task itself (plain `To`, sequential-split fragments,
   `do_try` bodies) the cells agree and the step joins. A unit-tier fixture
   pins the buffered-layer case: a `LayeredTo` joined step behind a Buffer
   layer returns `JoinSessionMissing` with zero writes.

### 3. Producer lending seam

`SqlProducer::call` branches once, BEFORE pool initialization (a joined step
must never check out a second connection):

- `JoinScope::current()` absent → today's pool path, byte-identical.
  This is exactly "not lexically inside a block": a `direct:` callee and
  every standalone step land here; no task hop can strip a baked scope.
- Present → joined path (fail-closed, never auto-commit):
  1. `current_block_session`() — absent, or its datasource differs from the
     step's: typed `JoinSessionMissing` (the load walk rejects foreign datasources,
     so a runtime mismatch is the miscompiled-session case; a buffered-layer
     hop lands here too).
  2. Baked scope ≠ `BlockSession::scope()` → typed
     `JoinScopeMismatch` (datasource, expected and found scope ids). Neither case
     ever falls back to auto-commit.
  3. Match → downcast the session to `SqlTxSession` (the downcast target
     the port's `Any` supertrait exists for) and lend: a new
     `SqlTxSession::lend` API takes the admission slot (`try_lock` →
     typed `Busy`, P6), runs the port `begin()` (Clean → BEGIN;
     Open → no-op; aborted → `SessionAborted` — the admission rejection for
     further SQL after a DB error), then hands `&mut AnyConnection` to the
     caller for one statement run through the existing `DbHandle` helpers
     (bind planning keeps working over the transaction connection —
     canonical "Bind path invariance inside joined steps"). A new
     `TxIo::lend` seam exposes the guarded connection; scripted test
     backends report it unavailable so unit fixtures keep their contract.
  4. A statement DB error marks `rollback_only` INSIDE the lend call, before
     the error returns to the pipeline (canonical "Handled joined DB errors
     are rollback-only"); the producer surfaces its existing classified
     error shape. Block-level outcomes stay the typed `TransactionError`
     set the segment already maps (604d).

### 4. Commit classes (604d, restated for the route level)

Definitive COMMIT rejection (PG severity `ERROR`, SQLSTATE class 23|40, P1's
23503) → typed `CommitFailed`, cleanup ROLLBACK within the grace,
route fails. Connection-fatal with no definitive outcome (P2's 57P01, Io,
grace elapsed) → `CommitUncertain` + discard-on-drop, no ROLLBACK issued,
no rollback claim, pool serves a replacement backend. The route-level error
carries the driver-level reason: `CommitFailed { datasource, reason }`
names the constraint error; `CommitUncertain { datasource }` is fatal to
the exchange.

## Affected crates

- `camel-core`: transacted compiler arm + `JoinScope` baking
  decorator, `CompilationContext.transacted_block` threading, dark-gate removal,
  `TransactedSegment::with_baked_scope`.
- `camel-component-sql`: producer join branch, `SqlTxSession::lend` +
  `TxIo::lend`.
- `camel-test`: the eleven prescribed fixtures in `crates/camel-test/tests/sql_transacted_test.rs`
  (extend, never rewrite), the failing-first route test.
- docs/`CONTEXT-MAP.md`/`AGENTS.md`: no code change; ADR-0101 unsoftened,
  wording updates, and the lane sweep stays green (the
  `crates/camel-test/tests/sql_transacted_test.rs` docker row and the camel-core/camel-component-sql local
  trigger rows already exist in `AGENTS.md ## COMPONENT LANES` — verify, do
  not add).

## Architecture boundaries

Port stays provider-neutral: camel-core resolves via the registry only; the
producer downcasts through the camel-api port (`Any` supertrait), never a
camel-core→camel-component-sql dependency. Statements execute only on the lent session
connection; bind planning remains the only bind path. No new route surface,
no camel-api changes (the join module exists), no new dependencies.
Data/control plane split holds: the block is one composite step in the
pipeline; the transaction lifecycle lives behind the port.

## Phases

### Phase 1: the block executes (runtime wiring)
- **Goal:** `BuilderStep::Transacted` lowers to a running segment; joined sql steps
  borrow the session; the failing-first route test turns green.
- **Dependencies:** archived sqltrans-exec runtime (landed); rc-ltfyp
  registration walk (landed).
- **Externally-visible types/interfaces:** none new (crate-private compiler
  arm; `with_baked_scope`, `lend`, `TxIo::lend` are crate-internal
  seams).
- **Deliverable:** failing-first route test committed, then the wiring
  commit.
- **Exit-criteria:** a route with a transacted block runs end to end against
  PG; the dark-behaviour assertion in `crates/camel-core/src/lifecycle/application/commands_tests.rs` is replaced to
  pin the new contract; unit-tier join-error fixtures (missing session,
  scope mismatch, buffered layer) pass; workspace lib tests + the clippy
  registry green.

### Phase 2: fixtures, docs
- **Goal:** the eleven prescribed fixtures real (P1–P6 + route cases), docs
  unsoftened.
- **Dependencies:** Phase 1.
- **Externally-visible types/interfaces:** none.
- **Deliverable:** `pg_p1_deferred_fk_violation_at_commit..pg_p6_try_lock_fails_fast` plus `route_transacted_block_commits` and its four sibling route
  fixtures; ADR-0101/sql docs/CONTEXT-MAP wording edits; lane sweep green
  (no new lane rows needed).
- **Exit-criteria:** PG lane green under `SQLTRANS_PG_URL` against the
  host-network container; `scripts/gates-lanes-test.sh` green; docs no longer say the block
  is dark/unwired.

## Alternatives considered

- Per-child `JoinScope` install (one task-local around each direct
  child's whole poll): REJECTED by the round-1 spec bless — a `LayeredTo`
  joined step behind a `tower::buffer::Buffer` runs on the buffer's worker
  task, observes neither cell, and would silently auto-commit. Replaced by
  the lexical per-step baking above.
- Producer decides on `BLOCK_SESSION` presence alone (no baked scope):
  rejected — the canonical spec requires the mismatched-scope rejection
  naming expected and found scope ids, which only per-step baking produces.
- Eager `begin()` at block entry: rejected — 604c §B pins lazy BEGIN at the
  first joined step; a block whose body touches no SQL must not emit BEGIN
  (R2 clean path).
- Threading the scope through the component endpoint API: rejected —
  camel-core cannot pass scope through the component boundary without an API
  change; the decorator wraps the resolved producer without touching the
  endpoint surface.
- Rejecting `LayeredTo`/`Layered` inside blocks at load: deferred — the walk
  admits them today; the runtime fail-closed (`JoinSessionMissing`) preserves the
  never-auto-commit invariant. A load-time rejection is a new slice with its
  own rejection variant (bd `rc-jrs8u`).
