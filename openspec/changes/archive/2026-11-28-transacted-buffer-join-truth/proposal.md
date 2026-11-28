# Proposal: transacted-buffer-join-truth

## Why

`openspec/specs/sql-transactions` asserts that a joined sql step behind a
`tower::buffer::Buffer` layer inside a `transacted` block fails closed with
`JoinSessionMissing`, because the block session is task-local and "never
crosses the hop". Mission 644 falsified that premise with an executable probe
(commit `08806650f`, preserved under
`.opencode/fleet/inbox/reference/transacted-layer-rejection-2026-11-28/`):
`tower::buffer::Buffer`'s worker only runs `poll_ready` + `call` and sends the
inner response future back to the caller; the future — in which `SqlProducer`
reads `JoinScope` and the block session — is polled by the caller task inside
`TransactedSegment`'s block-session scope. The buffered step joins.

Three comment sites plus the misleading unit test carry the false premise; a
fourth comment site (the module doc of `join_scope_baked.rs`) was found while
editing and is reported and parked, not rewritten. One is a unit test
(`joined_step_behind_buffer_layer_fails_join_session_missing`) that never
installed a `BlockSession` at all: its `JoinSessionMissing` is the ordinary
missing-session condition, not evidence of a hop-induced loss. A size check
fired independently: layer kind is unknowable in `camel-core`
(`Arc<dyn ProcessorLayer>` exposes only `wrap()`), and the DSL cannot author
layers, so no load-time rejection could prove itself. The declared-kind
option was rejected as YAGNI; no in-tree layer spawns the inner future.

## What Changes

Included:

- A delta to `openspec/specs/sql-transactions`: the "Route-level execution of
  the transacted block" requirement drops the Buffer narrowing and states
  that a buffered layer joins, because the worker returns the inner future to
  the caller. Scenario "a buffered layer inside a block fails closed" is
  replaced by "a buffered layer inside a block joins". Every other scenario
  is preserved verbatim.
- Comment corrections in the three named sites, by symbol:
  - `camel-sql`: the `BakedScopeFive` doc, the buffered-layer unit test's doc,
    its inline comment and its assertion message (the unit-test region);
  - `camel-sql`: the `run_joined_statement` guard comment;
  - `camel-core`: the `joined_sql_step_behind_buffer_layer_still_baked` test
    doc, its inline comment and its assertion message.

  Additional false premise found while editing, outside the four named sites:
  the module doc of `crates/camel-core/src/lifecycle/adapters/join_scope_baked.rs`
  says the task-local install happens on the `Buffer` worker. It happens on
  the polling caller. It is listed in the park and left unedited for the
  master's decision rather than silently rewritten.
- The mission-644 probe becomes the regression guard
  `buffered_layer_inside_a_block_joins_the_session`.
- The misleading unit test is repurposed as
  `baked_scope_is_present_without_a_block_session`; the ordinary
  missing-session pin is renamed `missing_block_session_still_fails_closed`;
  a new `buffered_layer_join_does_not_emit_join_session_missing` pin covers
  the producer seam.

Excluded: any loader rejection, any new `LayerFactory`/`ProcessorLayer` API,
any runtime behavior change, any new dependency.

## Acceptance criteria

- The canonical requirement and its scenario no longer claim that a Buffer hop
  loses the block session; every other scenario is byte-identical.
- The four prescribed tests exist under their exact names and pass.
- No corrected comment or assertion message in `camel-sql/src/producer.rs` or
  `camel-core/src/lifecycle/adapters/join_scope_baked.rs` claims that a
  `Buffer` worker installs or polls the task-locals. The module-doc sentence
  found outside the named sites is reported, not rewritten.
- `cargo test -p camel-component-sql` and `cargo test -p camel-core --lib`
  pass; the repository gate sweep is green.
- `openspec validate transacted-buffer-join-truth --type change` passes.

## Risk budget

Spec, comment and test correction. Production code changes are limited to
comments; no behavior change is intended. Acceptable risk: test renames in
the `camel-sql` and `camel-core` unit tiers. Out of bounds: touching
`crates/camel-test/tests/dev_watch*`, `scripts/xtask/**`, or any layer API.
