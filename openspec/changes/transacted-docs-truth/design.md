# Design: transacted-docs-truth

## Approach

Two minimal prose corrections, each proved against today's code before the
text is changed. No logic, no public surface, no test-contract change.

- **Finding A** (`rc-8hp2y`): replace the false Buffer mechanism sentence in
  the `join_scope_baked` module doc with the caller-polled-future mechanism.
  The module doc is the only remaining site of the falsified premise; the
  three sites mission 645 owned (producer.rs doc comments, producer.rs unit
  test, join_scope_baked.rs test comment) already state the truth.
- **Finding B** (`rc-7qbhe`): add one sentence to the Status paragraph of
  `docs/src/sql-transactions.md` naming the internal registration seam. The
  paragraph already says "passes the single load walk"; the missing seat is
  the pre-lowered `add_route_definition` path.
- Sweep the two candidate repeat sites (`docs/adr/0101-transacted-block-surface.md`
  §h, `openspec/specs/sql-transactions/spec.md` load-time validation
  requirement) and the `CONTEXT-MAP.md` Key Term; record the verdicts in the
  park.

## Affected crates

- `camel-core`: doc comment only in
  `src/lifecycle/adapters/join_scope_baked.rs`; compiled into the crate
  rustdoc, so `doc-build` (`RUSTDOCFLAGS="-D warnings"`) is the gate.
- `docs` (mdbook): `src/sql-transactions.md`, plus the `CONTEXT-MAP.md`
  Key Term at repo root. No crate behaviour involved.

## Architecture boundaries

The change stays in Runtime documentation. It restates the existing seam
topology; it does not move a walk, add a validator, or alter any
`TransactionError` variant. The `camel-api` port, `camel-dsl` lowering and
`camel-core` registry boundaries are untouched.

## Finding A — before / after

**Before** (`join_scope_baked.rs:22-25`):

> A `tower::buffer::Buffer` worker task calls the wrapper on its own task and
> the task-local install happens there — the scope still lands;

**After:**

> A `tower::buffer::Buffer` worker runs the wrapper's synchronous `call` on
> its own task but returns the inner response future to the caller, which
> polls it; [`JoinScope::set`] installs the scope while that future is polled,
> so the scope lands on the caller task;

**Code that proves it.** `JoinScopeBaked::call` returns
`Box::pin(scope.set(inner.call(exchange)))` (`join_scope_baked.rs:97-104`), and
`JoinScope::set` is documented and implemented as "Install `self` as
[`JOIN_SCOPE`] for the task that polls `fut`" →
`JOIN_SCOPE.scope(self.0, fut).await`
(`crates/camel-api/src/transaction/join.rs:147-154`). `Buffer`'s worker only
runs `poll_ready` + `call`; the response future is returned to the caller.
This contract is pinned executably by
`buffered_layer_inside_a_block_joins_the_session`
(`join_scope_baked.rs:479-620`), which records `(Some(5), true)` — baked scope
and block session both present — on the polling task under a multi-thread
runtime.

**Sibling sweep.** The module doc's handshake sentence ("onto the task that
actually polls the producer") remains true and is left as-is. The
`JoinScopeBaked` item doc at lines 72-73 ("handoffs to worker tasks keep the
scope with the producer rather than with the route task") is also true: it
says the scope VALUE travels with the cloned wrapper, while the task-local
install still happens when the caller polls the returned future. The corrected
test comment at lines 433-439 already states the mechanism.

## Finding B — before / after

**Before** (`docs/src/sql-transactions.md:21-26`):

> Bundle boot registers one `SqlTransactionManager` per catalog datasource, so
> a `transacted` block on a catalog datasource passes the single load walk,
> lowers to a running segment at route compile and executes.

**After** (the same paragraph plus one sentence, placed after "Joined SQL
steps borrow the block's lent session instead of checking out a pooled
connection of their own."):

> A pre-lowered `RouteDefinition` registered through
> `CamelContext::add_route_definition` takes the same walk at the internal
> registration seam, before route-add, so its typed rejections — structural,
> `ManagerMissing` and dialect — surface there.

**Code that proves it.** `handle_register_internal`
(`crates/camel-core/src/lifecycle/application/commands.rs:270-292`) calls
`crate::transacted_walk::walk_route_definition_transacted_blocks(&def,
&|datasource| deps.transaction_registry.get(datasource), &resolve_url)?`
before the duplicate-route check and before `execution.register_route(def)`.
`transacted_walk.rs:13-19` names the seam as "a third caller of the ONE
visitor"; the typed set is fixed by the module doc's precedence note
(`transacted_walk.rs:21-31`): structural checks, then manager
(`ManagerMissing`), then the dialect stage.

**Sibling sweep.** `docs/adr/0101-transacted-block-surface.md` §h
(lines 206-224) already names the declarative load path, canonical lowering
and the internal registration seam with `ManagerMissing`/dialect resolution;
the canonical `openspec/specs/sql-transactions/spec.md:46-61` already names
all three entry points. The `CONTEXT-MAP.md` Key Term (line 250) repeats the
load-walk description without the seam, so it gains one clause — "A pre-lowered
`RouteDefinition` registered through `CamelContext::add_route_definition` runs
the same walk at the internal registration seam before route-add." — and is
listed in the park. Both files are otherwise consistent.

## No phases

Single coherent slice: two prose fixes and their sweeps. No `## Phase N`
headings in `tasks.md`.

## Alternatives considered

- **Leave the module doc alone** — rejected: it asserts a falsified mechanism
  and readers cite it as the placement contract behind `Buffer`.
- **Rewrite the whole `Placement` section** — rejected: mission 645 already
  made the surrounding text true; a local sentence swap is the smallest
  truthful diff.
- **Add a regression test for the prose** — rejected: no behaviour change; the
  existing Buffer test already pins the mechanism the new sentence describes.
- **Fold Finding B into a broader docs rewrite** — rejected: rc-ggo3d already
  rewrote the Status paragraph; only the seam sentence is missing.
