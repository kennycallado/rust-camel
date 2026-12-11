# Proposal: on-exceptions-retry-inherit

## Why

A declarative route that sets a route-level `error_handler.retry` and also
declares any `on_exceptions` clause loses the route retry entirely.
`compile_error_handler_with` (`crates/camel-dsl/src/compile.rs:1007`) applies
the route-level `retry` only in the `else` branch at line 1168 — the branch
that runs when the route has no `on_exceptions` at all. A clause without its
own `retry` therefore leaves the matched error with zero redeliveries, and an
error that matches no clause also gets zero. Telephony hit exactly this: the
target ran once instead of five times.

Expected semantics: the route-level retry is the default redelivery policy.
A clause with its own `retry` overrides it entirely. A clause without `retry`
inherits it. Errors that match no clause still get it. No retry anywhere
means zero redeliveries — pinned scenario (a) stays green.

## What Changes

- `camel-dsl`: `compile_error_handler_with` materializes each clause with the
  inherited policy (clause `retry` wins, else route `retry`) and appends the
  route-retry catch-all policy after the authored clauses instead of in an
  `else` branch. Authored clause order, `handled_by`/`handled`/`continued`
  composition, `CamelRedelivered*` header accounting, and the DLC path do not
  change.
- `camel-dsl` tests: one new integration test file with the five-case
  inheritance matrix (inherited, overridden, unmatched, absent, route-only).
  Cases inherited and unmatched are red on `9dfc77c12`; the other three pin
  behavior that must stay green.
- Spec delta (`error-handler` capability): one ADDED requirement, "route-level
  retry is the default policy", with four scenarios. No existing requirement
  or scenario is modified; scenario (a) stays byte-identical.

Excluded: `camel-processor` and `camel-core` runtime retry code (the defect is
in the dsl lowering), `camel-api` builder changes, transacted-block
rejections, business-error redelivery exemption.

## Acceptance criteria

- Route retry 4 + clause without retry, matching non-business error: 5 step
  invocations, `CamelRedeliveryMaxCounter` = 4.
- Route retry 4 + clause with retry 2, matching non-business error: 3
  invocations, `CamelRedeliveryMaxCounter` = 2 (override, no field merge).
- Route retry 4 + clause that does not match the error: 5 invocations,
  `CamelRedeliveryMaxCounter` = 4.
- Clause without retry, no route retry, matching non-business error: 1
  invocation, no `CamelRedelivered` header.
- Route retry 4, no clauses: 5 invocations, `CamelRedeliveryMaxCounter` = 4
  (verified on the DLC-delivered exchange).
- All existing pinned error-handler suites stay green, including the
  business-error no-redelivery scenarios.

## Risk budget

Acceptable: dsl-only behavior change behind an existing YAML surface that
already parses both retry blocks; tests run with 1 ms backoff. Out of bounds:
runtime retry/redelivery changes in `camel-processor`/`camel-core`, builder
API changes in `camel-api`, any edit to the existing `error-handler`
requirement that owns scenario (a).

Refs: bd `rc-dtbi7`.
