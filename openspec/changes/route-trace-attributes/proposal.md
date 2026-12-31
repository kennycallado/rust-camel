# Proposal: route-trace-attributes

## Why

ADR-0108 and the canonical `trace-model` requirement "Route-level trace
attributes enrich the root span" define a route-level `trace.attributes`
block, but the DSL rejects `trace` and no load-time validation exists
(bd `rc-ru8w7`, Follow-up A of `user-telemetry-contract`). Operators need
the declaration surface and its load-time gates before Follow-up B can
attach the values to the root span.

## What Changes

- `RouteDslRoute` (camel-dsl) and `RouteDefinition` (camel-core) gain the
  route-level `trace` block carrying `attributes` only. Unknown `trace` keys
  (`name`, `scope`, `events`) fail route load through
  `CamelError::RouteError` naming the route and the path; non-map
  `attributes` and non-scalar values fail the same shape surface.
- `TraceAttributeError` + `CamelError::TraceAttribute` in camel-api carry
  the semantic load-time failures: `InvalidKey`, `ReservedKey`,
  `ExpressionValue`, `ValueTooLong`, `TooManyAttributes`, with the paths
  `trace.attributes.<key>` (entries) and `trace.attributes` (count).
- One validator in camel-api enforces the grammar, reserved keys (reserved
  detection before grammar), scalar value types, 256-character string cap,
  16-entry cap, and residual `${` / `#{` rejection after env substitution.
  camel-dsl validates the block at route load; camel-core re-validates at
  staging so an invalid programmatic `RouteDefinition` is never installed.
- The DSL schema is regenerated from the AST (`cargo xtask schema`), which
  updates `schemas/dsl/route-schema.json`, the camel-lint embedded copy, and
  the generated TS artifact `schemas/ts/RouteDslRoute.ts`. Minimal DSL syntax
  doc update in `docs/src/yaml-dsl/route-level-config.md`.
- Explicitly excluded: Follow-up B (root-span attachment/export) and the
  scope of Follow-ups C-F; no other crates beyond the two mechanical
  collateral paths named under Risk budget.

## Acceptance criteria

- Every scenario and clause of the ticket passes deterministic tests: exact
  error variants/fields, paths, reserved-before-grammar precedence,
  17-attribute count (`TooManyAttributes { count: 17, max: 16 }`), 257-char
  value (`ValueTooLong { len: 257, max: 256 }`), shape errors through
  `CamelError::RouteError`, `${env:}` placeholder resolution before typed
  validation, and no route installed on any failure.
- `cargo xtask schema --check` exits 0; the canonical schema and camel-lint
  copy match; `openspec validate route-trace-attributes --strict` passes.
- Ticket gates pass from the worktree (tests, clippy, fmt, build, workspace
  lib, hexagonal boundaries, lint-metric-labels, lint-doc-links,
  gates-local.sh).

## Risk budget

- Scope authorization (mission 862 Amendment 1, 2026-12-31): the mission
  explicitly adds `schemas/ts/RouteDslRoute.ts` (generated TS output of the
  same xtask schema generator) and ONLY the six `trace_attributes: None` lines
  in the existing `DeclarativeRoute` struct literals of
  `crates/camel-test/tests/bean_integration_test.rs` (precedent commit
  c0eb7053c). No other crate or file is touched; both changes are
  behaviour-neutral.
- Existing route root span and step spans are unchanged; tracing export is
  untouched until Follow-up B.
