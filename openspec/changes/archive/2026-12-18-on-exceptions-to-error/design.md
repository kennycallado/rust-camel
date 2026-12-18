# Design: on-exceptions-to-error

## Audit: what a clause's inline `steps` can lower to

`compile_declarative_steps` lowers authored clause steps through
`compile_declarative_step_with_threshold` (`camel-dsl/src/compile.rs`). The
inline filter keeps only `BuilderStep::Processor`/`BuilderStep::Classified`;
everything else is dropped. Complete classification of every authored
`DeclarativeStep` variant:

**Class E — executable inline (kept, unchanged).** Lower to pre-built
processors the filter keeps:
- `Log` (literal message) → `Classified` (pure `LogProcessor`)
- `ContentNegotiation` → `Classified` (pure)
- `StreamCache` → `Classified` (pure `StreamCacheService`)
- `ConvertBodyTo` → `Classified` (pure)
- `Marshal` / `ResponseMarshal` (no schema) → `Processor` (opaque `MarshalService`)
- `Unmarshal` → `Processor` (opaque `UnmarshalService`)

**Class T — transacted (hard rejection already, unchanged).**
- `Transacted` → `BuilderStep::Transacted { .. }`; the
  `lowered_steps_contain_transacted` scan (recursive, via
  `lowered_child_steps`) fires
  `RouteError("error_handler.on_exceptions: a transacted block is not
  supported inline — use handled_by instead")` before the filter.

**Class D — destination-URI routing steps (the bug family).**
- `To` → `BuilderStep::To(uri)` — **dropped silently today** (rc-bh0ct). A
  `to:` step is an endpoint-URI routing hop resolved at route start by the
  CamelContext; it is NOT a registry-resolution step, so the warn text is
  false for it.
- `WireTap` → `BuilderStep::WireTap { uri }` — same family, dropped with the
  same misleading warn today. Out of this change's scope (deliverable tests
  and canon name `to:` only); recorded as a bd follow-up candidate.
- `Enrich` / `PollEnrich` → `BuilderStep::Enrich`/`PollEnrich` (URI-bearing)
  — dropped with the generic warn; same disposition as Class U.

**Class U — unsupported inline steps (existing warn + generic error behaviour,
unchanged).** Every remaining variant lowers to a declarative carrier,
composite, or routing primitive the inline opaque pipeline cannot host; the
existing filtered warn / generic `handled=true` error describe them. The
warn's "require registry resolution" text is historical, not per-variant
truth (e.g. `Stop` lowers directly to `BuilderStep::Stop`, compile.rs:1542,
and needs no registry lookup): `SetHeader`, `SetHeaderIfAbsent`,
`Throw`, `RemoveHeader`, `SetProperty`, `SetBody`, `Log` (expression),
`Script`, `Stop`, `Filter`, `Function`, `Choice`, `Split`, `Aggregate`,
`Throttle`, `LoadBalance`, `Multicast`, `DynamicRouter`, `RoutingSlip`,
`RecipientList`, `Validate`, `Bean`, `Delay`, `Loop`, `IdempotentConsumer`,
`Cache`, `CacheInvalidate`, `CachePeekStale`, `CacheClear`, `CacheStats`,
`ClaimCheck`, `Sampling`, `Sort`, `Resequence`, `Metric`, `DoTry`.

### What `to:` means in a clause

Routing the exchange to another endpoint from an exception clause is exactly
what the canon `handled_by` field does (error-handler spec "clause-level
handled_by delegation"). A `to:` inside inline `steps` cannot be composed
into the clause pipeline: the pipeline is built as an opaque processor chain
(`compose_pipeline(CompiledStep::Process …)`) that the route walk never
visits, so `BuilderStep::To` would need endpoint resolution and dispatch
inside the error-handler builder — a new runtime capability, not a bug fix.

### Existing test coverage

- Inline clause steps + transacted block:
  `transacted_load_rejections.rs::on_exception_clause_transacted_rejected_typed_inline`
  (fixture at lines 305-317 — note it nests a `to:` INSIDE the transacted
  block, which is why the transacted scan must keep precedence over the new
  `to:` scan),
  `transacted_load_wiring_test.rs::inline_on_exceptions_clause_rejects_a_transacted_block`.
- `handled_by` delegation, retry composition, disposition:
  `on_exception_code_tests.rs`, `on_exceptions_retry_inherit_test.rs`,
  error-handler canon scenarios (a)–(h).
- No test today covers a `to:` (or any non-transacted unsupported step) in a
  clause — the drop is unobserved.

### Canon rules

`openspec/specs/error-handler/spec.md`: "typed layout conflicts and hard load
errors" (steps+handled_by conflict) is the closest load-error requirement;
nothing covers inline-step content. `openspec/specs/dsl/spec.md`: the
"on_exceptions wildcard clause" requirement lists `steps` among clause fields
without constraining step kinds. Both stay untouched (MODIFIED avoided);
the delta is an ADD-only requirement in the error-handler domain.

## Approach

Chosen behaviour: the order's default — **reject at load**, never support
`to:` inline. In `camel-dsl/src/compile.rs`, right after the transacted scan,
add a recursive scan `lowered_steps_contain_to` (mirrors
`lowered_steps_contain_transacted`, reusing `lowered_child_steps`) over the
compiled clause steps; on hit return
`CamelError::RouteError("error_handler.on_exceptions: a `to:` step is not
supported inline — use handled_by instead")`. Load-error precedence, full
chain: (1) `validate_error_handler`'s typed steps+`handled_by` conflict
(`OnExceptionStepsHandledByConflict`, compile.rs:2916-2937) fires before any
clause-step lowering; (2) clause-step lowering; (3) the transacted-block
rejection (compile.rs:1109-1115); (4) the new `to:` rejection — this places
it before the unsupported-step filter (5), the filtered warn (6), and the
generic `handled=true` error (7). Ordering is pinned by test, not by log
capture: a mixed clause (executable + unsupported + `to:` steps,
`handled` unset) warns and loads today and must fail with the specific error
after the change — reachable only if the scan precedes the filter. No
tracing-capture helper is added, and no spec text promises "no warn
emitted"; tests assert stable message substrings of the `RouteError`
(no new typed variant). Recursion at any depth matches the transacted
precedent: a `to:` nested in a clause-level `filter:` vanishes just as
silently today.

Why rejection over support (justification per the order's audit duty):
canon routes clause-endpoint delegation through `handled_by` (with retry
composition, tap semantics, and dispatch-boundary guarantees); inline `to:`
would duplicate that semantic on a second authoring idiom inside an opaque
pipeline, requiring new builder runtime. No canon requirement promises `to:`
inline.

## Affected crates

- `camel-dsl`: one scan function + one rejection arm in the clause lowering;
  new test file; no public API change.

## Architecture boundaries

DSL-layer load-time validation only (same seam as the transacted scan).
Runtime (camel-core), components, and services are untouched; the error
hierarchy reuses the existing `CamelError::RouteError`.

## Alternatives considered

- **Support `to:` inline** — rejected: new error-handler-builder runtime
  (endpoint resolution + dispatch), duplicates canon `handled_by`, no canon
  coverage.
- **Reject every non-inline step kind with a specific error** — rejected:
  would delete the existing filtered warn and generic `handled=true` error,
  which the order pins as unchanged legitimate paths.
- **Extend the rejection to `wire_tap` now** — deferred: same family, but the
  deliverable and canon scenario name `to:`; recorded as follow-up.

## Docs

`docs/src/concepts/error-handling.md` documents the clause load-error layouts;
add `to:` in clause `steps` as a load error beside the two existing bullets.
