# Proposal: transacted-load-gate

## Why

`camel run` fails before execution for every structurally clean `transacted`
block: `no TransactionManager for datasource 'pg'`. The DSL load choke point
(`camel-dsl/src/compile.rs:309-316`,
`compile_declarative_route_with_stream_cache_threshold`) delegates to the
lowering walk with an always-absent manager resolver — a dark contract from
sqltrans slice 1. Slice 2 landed the runtime side (bundle boot registers one
`SqlTransactionManager` per catalog datasource; the route controller holds the
same registry and the registration seam resolves against it, failing closed
with the typed `ManagerMissing`), but nobody threaded that registry into the
parse entry — no resolver-aware parse entry exists, so the empty parse gate
wins on EVERY load path, not only the CLI.

bd: rc-zr866 (p1, bug). Reported 2026-12-01 on v0.71.0.

## What Changes

- One gate decides manager existence, and it is the one with the registry
  (route build: `add_route_definition` through the registration seam).
- The DSL lowering keeps every structural + per-arm check at parse and stops
  failing on a datasource it cannot resolve: "caller has no registry" is
  represented as `None` — distinct from "a registry was supplied and does not
  have it", which stays a typed fail-closed `ManagerMissing`.
- Production parse entries (`parse_yaml`, `parse_yaml_with_threshold`,
  `parse_yaml_with_threshold_and_security`, `parse_routes_with_env`, JSON and
  template siblings, bundle boot) pass `None` and defer.
- The existing typed route-build rejection is proven, not rewritten.
- A `transacted` block inside an inline `on_exceptions` clause is rejected
  explicitly at parse (typed, pointing at `handled_by`) instead of being
  silently dropped once parse defers.
- The `camel run` route-add seam passes `CamelError::Transaction` through
  typed instead of stringifying it into a route error.
- Out of scope: `camel-api` port changes, `SqlTransactionManager` changes, new
  dependencies, Docker/runtime fixtures (CI owns them). One declared
  test-only exception: camel-bundles' `bundle_boot_rejects_block` unit
  codifies the dark contract and flips with it (no camel-bundles behavior
  change).

## Acceptance criteria

- A parse entry without a registry accepts a clean Managed block (defers).
- Route build fails closed with typed `ManagerMissing` naming the datasource
  when the registry lacks it, and accepts when it has it (context with a
  registered manager).
- Structural rejections keep firing at parse, before route build.
- The `Auto` path is unchanged.

## Risk budget

Low: the parse gate loosens only for the manager tail; structural and per-arm
rejections are untouched. The typed error crosses the existing registration
port unchanged. Max blast radius: `camel-dsl` + `camel-core` + `camel-cli`
(the run-seam typed pass-through, committed unconditionally in the design)
plus the declared test-only camel-bundles flip.
