# Design: on-exceptions-retry-inherit

## Approach

The defect is in the dsl lowering, not in the runtime. Recon on `9dfc77c12`
(probe, verified):

1. `ErrorHandlerConfig.policies` (`camel-api/src/error_handler.rs:231`) is a
   `Vec<ExceptionPolicy>` evaluated in order, first match wins. A policy with
   `retry: Some(RedeliveryPolicy)` redelivers; a policy with `retry: None` does
   not.
2. `compile_error_handler_with` starts from `log_only()`/`dead_letter_channel`
   (no retry), gives each clause its own `retry` only when present, and applies
   the route-level `def.retry` only in the `else` arm at line 1168 — reachable
   only when the route has no `on_exceptions`.
3. The runtime redelivery engine (`camel-processor/src/error_handler.rs`)
   writes `CamelRedelivered`, `CamelRedeliveryCounter`, and
   `CamelRedeliveryMaxCounter` on `ex.input` during redelivery, and never
   redelivers a `Business` error (pinned requirement "business error
   observability and failure policy"; oracle pinning tests
   `camel-core/tests/error_handler_retry_without_dlc_test.rs` redeliver
   `ProcessorError` 1+N times). The fix therefore concerns which policy
   applies, not how redelivery runs.

### Semantics (normative)

- The route-level `error_handler.retry` is the default redelivery policy.
- A clause that declares its own `retry` overrides it entirely. No field-wise
  merge of backoff values.
- A clause that omits `retry` inherits the route policy.
- An error that matches no clause still gets the route policy: the catch-all
  policy (`|_| true`, disposition Propagate) is appended after every authored
  clause, so first-match-wins keeps specific clauses ahead of it.
- No route retry and no clause retry means zero redeliveries. Pinned scenario
  (a) stays verbatim and green.

### Fix location: camel-dsl, not camel-api

`ErrorHandlerConfig` is a neutral container; appending policies in evaluation
order already expresses everything needed. The defect is which policies the
declarative schema produces — a dsl semantic. A builder-level "default retry"
concept would add camel-api surface for a problem only the dsl has.

### Change shape (compile.rs only)

- In the clause loop, compute `effective_retry = clause.retry.or(def.retry)`
  (by reference) and apply it. This replaces the `if let Some(retry) =
  clause.retry` block.
- Replace `else if let Some(retry) = def.retry` with a standalone `if let
  Some(retry) = def.retry` placed after the clause loop, so the catch-all is
  appended last for both the with-clauses and no-clauses shapes.
- Factor the duplicated retry-application block (clause branch and catch-all
  branch) into one local helper taking `ExceptionPolicyBuilder` by value
  (`camel_api::error_handler::ExceptionPolicyBuilder` is public).

### Test observability

`crates/camel-dsl/tests/on_exception_code_tests.rs` already runs YAML routes
through a real `CamelContext` with `direct`/`mock` components; a counting
failing processor behind `direct:fail` makes the attempt count observable, and
handled clauses return the exchange so `ex.input.header(...)` is readable. For
propagating shapes (unmatched, route-only) the route carries a
`dead_letter_channel: "mock:dlc"`; the mock sink records the delivered
exchange with its headers. All backoffs use 1 ms / multiplier 1.0.

The attempt count and `CamelRedeliveryMaxCounter` pin the `max_attempts`
override, but at 1 ms/1 ms they cannot distinguish merged backoff fields.
The override is therefore pinned at two levels: the integration test pins
the attempt count, and a compile.rs `#[cfg(test)]` unit calls
`compile_error_handler_with` directly and asserts the matching clause
policy's `RedeliveryPolicy` equals the clause block's values (attempts,
initial delay, multiplier, max delay), not the route block's.

The requirement sentence "a `handled_by` clause that inherits the route
policy delegates once the redeliveries are exhausted" rides on the
inherited and override cases plus the pinned scenario (b) composition
(`camel-test/tests/on_exceptions_handled_by_test.rs`): inheritance changes
only which `RedeliveryPolicy` a clause's policy carries, never the
delegation composition, so no dedicated sixth matrix case is added.

## Affected crates

- `camel-dsl`: `src/compile.rs` (lowering), `tests/on_exceptions_retry_inherit_test.rs` (new).

No other crate changes. Runtime redelivery, header accounting, DLC dispatch,
`handled_by`, `use_original_message`, and transacted rejections are untouched.

## Architecture boundaries

DSL (control-plane configuration) change only; the data plane
(`camel-processor` runtime) already implements redelivery and the business
exemption. ADR-0019 (`onException().maximumRedeliveries().handled(true).to()`
parity) defines the composition this change extends: route-level retry becomes
the default that clause-level blocks override, matching Apache Camel
`onException` inheritance semantics.

## Risk

Low. The YAML surface already parses both retry blocks; no schema change.
The red cases are provably red on `9dfc77c12`: for the inherited shape the
clause matches on main but its policy carries `retry: None`, and for the
unmatched shape no policy matches at all — either way the step runs once
instead of five. Guard cases (override, absent, route-only) are green on
main by construction and pin the new code paths against regression. Pinned
business-error scenarios stay green because the exemption lives in the
runtime, which is not touched.
