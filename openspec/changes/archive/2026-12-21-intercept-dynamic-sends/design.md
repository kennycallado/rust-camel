# Design: intercept-dynamic-sends

## Probe log (behavioral probes, mission order deliverable 1)

- **P1 — `None` handling follows the pipeline's error-or-skip policy.**
  `EndpointPipelineService::resolve` (endpoint_pipeline.rs:74-85) turns a
  resolver `None` into `Err(ProcessorError("Invalid endpoint: <redacted>"))`
  unless the step's `ignore_invalid_endpoints` is enabled (then a debug log
  plus `Ok(None)`; the services' `None => continue` arms
  — recipient_list.rs:176, routing_slip.rs:64, dynamic_router.rs:94 — run
  only in that tolerated mode). RecipientList hardcodes
  `ignore_invalid_endpoints: false` (recipient_list.rs:26-30), so `None` is
  always a loud failure there; RecipientList's ADR-0058 zero-success guard
  covers *called* recipients, not missing processors. An intercepted-URI
  `None` would therefore ride operator tolerance settings instead of stating
  the interception contract, and in the tolerated mode it would drop the
  send with a debug-level log — rejected as not loud enough for an
  interception-semantics error (LayeredTo+DivertCopyTo precedent,
  endpoints.rs:198).
- **P2 — `EndpointResolver` has no error channel.** camel-api defines it
  as `Arc<dyn Fn(&str) -> Option<BoxProcessor>>`
  (`endpoint_pipeline.rs`); changing it would touch camel-api, which the
  mission forbids. The only loud channel inside the signature is
  `Some(processor)` where the processor returns `Err` deterministically.
- **P3 — cache wrap order.** `EndpointPipeline::resolve` caches per
  REQUEST URI around the resolver call (endpoint_pipeline.rs:57-69). A
  substitution inside the closure is cache-correct because rules freeze
  before first route registration (canon: "Rules freeze..."), so the same
  request URI always substitutes to the same target for the context's
  lifetime. A cached error processor likewise repeats deterministically.
- **P4 — runtime divert composition cannot reproduce static divert
  invariants.** `compile_divert` (endpoints.rs:108-152) shares the
  WireTap admission gate between the tap processor and a
  `CompositeStepLifecycle` handle so shutdown drains in-flight copies;
  both legs get endpoint lifecycles via `resolve_producer_with_lifecycle`,
  which needs `&CompilationContext` — unavailable inside the resolver
  closure. A per-resolution composed tap would have no drain-on-shutdown
  and per-send endpoint churn; lifecycle semantics would silently degrade.
- **P5 — wiring feasibility.** `CompilationContext.intercept: InterceptRules`
  (step_compilers/mod.rs:195); `InterceptRules` is `Clone`
  (intercept.rs:24). All six resolver constructions live in one file
  (`step_compilers/routing.rs:34,77,96,130,148,196`) and already hold
  `&ctx`.
- **P6 — construction-path audit.** `make_endpoint_resolver` is the ONLY
  production `EndpointResolver` construction in the workspace (grep;
  camel-processor mentions are test stubs). Its doc comment's
  "step_resolution.rs" reference is stale — callers are in routing.rs;
  fixed in passing. Send-point audit: `Enrich` resolves a producer WITHOUT
  an intercept lookup (transforms.rs:32-40, explicit comment) — out of
  scope, and the Skip requirement's scope enumerates the intercepted send
  points instead of claiming all send points.
- **P7 — canon.** `openspec/specs/route-interception/spec.md` states Skip
  generically ("apply SkipTo by substituting the target URI before the
  original URI's component is resolved") — today's dynamic gap violates
  it. The Divert requirement never scopes the send kind; the LayeredTo
  rejection is not canonized. Delta needed (see specs/).

## Approach

Extend `make_endpoint_resolver` with a fourth parameter
`intercept: InterceptRules`; the six routing.rs sites pass
`ctx.intercept.clone()`. Inside the closure, before `parse_uri`:

- `lookup(uri) == Some(SkipTo { uri: target })` → substitute `target` for
  `uri` and fall through the normal resolution path. Single lookup, no
  recursion — the target is not re-looked-up, exactly like the static
  `To` path (endpoints.rs:172-174). Target resolution failure → `None`,
  which follows the sending step's endpoint-resolution policy via the
  pipeline (P1: loud `Err` by default; skipped only when the step opted
  into `ignore_invalid_endpoints`). Never falls back to the original URI.
- `lookup(uri) == Some(DivertCopyTo { .. })` → return
  `Some(BoxProcessor)` whose `call` always yields
  `Err(CamelError::RouteError(...))` naming the unsupported action and
  the URI as rendered by `camel_api::redact::redact_url_fail_closed` —
  the raw URI is used for rule matching only, never in the message.
  The guarantee is per recipient and rides the sending step's
  recipient-error policy: sole recipient → zero-success guard fails the
  step; `stop_on_exception=false` with other successes → tolerated like
  any recipient error; `stop_on_exception=true` → the step fails fast
  with the first observed recipient error (the divert failure when it is
  the only failing recipient), matching the existing fail-fast policy
  (recipient_list.rs:104-109).
  Loud per P1/P2; deterministic per P3; honest per P4. The static divert
  path is untouched.
- `lookup(uri) == None` → unchanged behavior.

Tests author dynamic sends with a file-local stub `Language`
(runtime-evaluated URI strings, no feature-gated languages — pattern:
`runtime_commands_test.rs::TestMutLang`) driving
`DeclarativeRecipientList` / `DeclarativeRoutingSlip` /
`DeclarativeDynamicRouter`, with `mock:`/`direct:`/`seda:` components from
the existing `route_interception/common.rs` harness.

## Affected crates

- `camel-core`: `endpoint_resolver_factory.rs` (signature + closure),
  `step_compilers/routing.rs` (six call sites), factory unit tests, new
  `tests/route_interception/dynamic_sends.rs`, one CONTEXT.md sentence,
  minimal glossary alignment in root `CONTEXT-MAP.md` (Interception entry:
  compile-time rule capture, send-time matching for dynamic sends).
- None other. camel-api and camel-processor are consumed, not modified.

## Architecture boundaries

Interception stays data-plane compile-time composition (canon
"Interception stays in the data plane"): the frozen rules are threaded
into the compiler-built closure at route compile time — no control-plane
query types, no runtime rule mutation. The hexagonal boundary suite
(`hexagonal_architecture_boundaries_test`) must stay green.

## Alternatives considered

- **Runtime divert composition in the resolver** (mission option a):
  rejected — P4; silently degraded drain/gate semantics contradict the
  divert canon scenarios (lifecycle drain, admission reopen).
- **Return `None` for DivertCopyTo matches**: rejected — P1; it would ride
  the step's `ignore_invalid_endpoints` tolerance (debug-log skip in the
  tolerated mode) instead of stating the interception contract loudly and
  deterministically.
- **Reject DivertCopyTo rules at compile time when a dynamic step
  exists**: rejected — the matched URI is only known at send time; a
  blanket ban would break rules that never collide with dynamic URIs.
- **Change `EndpointResolver` to return `Result`**: rejected — camel-api
  surface change beyond mission scope (P2).

## Decision record

DivertCopyTo on dynamic sends: **explicitly unsupported with a loud,
deterministic send-time error** (mission option b). Recorded in the spec
delta and CONTEXT.md.
