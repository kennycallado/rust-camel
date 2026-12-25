# Design: embedding-auth-dispatch

## Probe evidence (red on main `1b98e9925`, bd rc-4y3th)

`crates/camel-core/tests/embedding_dispatch_auth_test.rs` (written in the
worktree at main HEAD, before any source change):

- `embedding_compile_denies_carrierless_exchange` — FAILED: "the compiled
  pipeline RAN an exchange with no kernel carrier — dispatch authentication
  is not enforced on the embedding path"
- `embedding_compile_with_generation_denies_carrierless_exchange` — FAILED
  (same observable)
- Command: `cargo test -p camel-core --test embedding_dispatch_auth_test`
  → 2 failed, 0 passed. The bug is reproducible; no park needed.

Root cause confirmed by reading: `compile_route_impl`
(`route_compiler_ext.rs:751`) builds the pipeline with `def.security_policy`
only; it never calls `compile_route_security_plan` and never applies
`camel_auth::enforce_dispatch`. Classification runs only on the managed
path (`route_controller.rs:717-730`); dispatch denial only in the
controller/consumer dispatch path (`route_controller_trait.rs:144`,
call sites :527/:679).

## Approach

**Single source of classification.** `compile_route_impl` compiles the
route's plan with the SAME `compile_route_security_plan` the managed path
uses, before `def` is partially moved (next to `transport`/`reply_seam`,
~line 779), with the same empty-`ProviderRegistry` fallback as
`build_managed_route` (`route_controller.rs:721-728`). A classification
failure aborts the embedding compile exactly as staging does
(`CamelError::RouteError` naming the route). No classifier duplication.

**Dispatch gate, outermost, readiness-isolating.** New private tower
`Layer`/`Service` in `camel-core`'s `route_security.rs` (next to the
classifier), holding the cloned `RouteSecurityPlan`. On `call`:
`camel_auth::enforce_dispatch` (plan, exchange) — `Err` returns the raw
denial (`CamelError::Unauthenticated`) to the pipeline caller without
touching the inner service. On `Ok`, `call` takes one owned instance of
the inner service (`let mut svc = self.inner.clone()`; or `mem::replace`
with a clone placeholder, which is equivalent) and returns a future that
runs `svc.ready().await?` and then `svc.call(exchange).await` on THAT
instance. No instance that has not been readied is ever called. The `Err`
from readiness propagates verbatim on the admitted path. The denial path
(`Err` from `enforce_dispatch`) never clones, polls or calls the inner
service. The gate's `poll_ready` stays unconditionally `Ready(Ok(()))`.
Rationale (ruling e_opus 831, round 3): `CircuitBreakerService::call`
does not gate — it trusts that `poll_ready` already ran on the instance
being called and claims the half-open probe slot there
(`circuit_breaker.rs:263-315,345-350`); a gate that called an unreadied
clone would let concurrent admitted calls through a half-open breaker
where only one probe is allowed. `Public` plans and `None` plans
(non-consumer routes) never wrap.

`poll_ready` contract (review round 2 blocker, probe-backed): the gate
returns `Poll::Ready(Ok(()))` UNCONDITIONALLY — it MUST NOT forward
downstream readiness. `SequentialPipeline::poll_ready` /
`TracedPipeline::poll_ready` on non-handler routes propagate the first
step's `Pending`/`Err` verbatim (`route_compiler.rs:412-435,477-500`), so a
forwarding gate lets downstream readiness preempt the raw denial.
`dispatch_gate_readiness_probe.rs` (temporary evidence file, deleted with
its assertions folded into the gate's in-crate property tests) proves the
property both ways:

- Forwarding gate + never-ready inner: the denial NEVER surfaces (100 ms
  timeout stall); the inner step was polled first.
- Forwarding gate + err-ready inner: the UNRELATED inner readiness error
  surfaces as the oneshot result (`ProcessorError`, not
  `Unauthenticated`); tower fails on readiness Err without calling.
- Isolating gate (always-Ready `poll_ready`) on both shapes: the raw
  `Unauthenticated` denial returns immediately; the inner step is neither
  polled nor called.

Placement is deliberately OUTERMOST in `compile_route_impl` — wrapping the
finished pipeline (after `build_eh_config_pipeline`, after the UoW wrap at
~:849, around `scope_branch_mode`):

```
pipeline = build_eh_config_pipeline(...);   // error handler + policy layer + steps inside
if let Some(uow) = ... { pipeline = uow_wrap(pipeline); }
if enforce { pipeline = BoxProcessor::new(DispatchPlanGate::new(plan).layer(pipeline)); }
CompiledPipeline { processor: scope_branch_mode(pipeline), .. }
```

Rationale (review round 1, fix 1): the managed dispatch check
(`strict_dispatch_denies`) denies BEFORE the pipeline exists; putting the
gate inside `RouteChannelService`'s `security` slot would forward denials
to `handler.handle_boundary`, where a configured error handler can run
exception steps, return `Ok`, and where UoW failure hooks fire
(`route_compiler.rs:1007-1016`, `error_handler.rs:643-742`,
`exchange_uow.rs:81-109`) — an absorbable denial is not the controller
contract. The outermost wrap makes the denial a raw error returned to the
caller, ahead of handler, UoW hooks, and steps. This also keeps
`build_eh_config_pipeline`'s signature untouched.

**Constructor scoping (review round 1, fix 2).** The gate attaches ONLY in
the two PUBLIC embedding constructors
(`compile_route_definition`, `compile_route_definition_with_generation`).
The internal swap constructors (`compile_route_definition_pipeline`,
`compile_route_definition_dry_pipeline`) stay gate-free: they feed
`apply_swap` (`reload_actions.rs:126-162,229-245`), which replaces a
running route's processor WITHOUT replacing the managed plan — a gated swap
pipeline would check the NEW definition's plan while controller dispatch
checks the OLD plan's carrier binding, so an old-provider carrier could
pass dispatch and then fail the pipeline gate (plan/pipeline divergence).
Gate-free internal constructors keep managed hot-reload semantics
byte-for-byte; the managed plan + `strict_dispatch_denies` remain the sole
swap-path enforcement (as today). bd's scope note ("cover EVERY public
pipeline constructor") names the public pair — both are covered.
Implementation shape: `compile_route_impl` gains a `DispatchEnforcement`
enum parameter (`Embedded` → classify + gate; `Managed` → unchanged
behavior); the public constructors pass `Embedded`.

**Controller path unchanged.** `add_route`/staging/dispatch are untouched.
Native regression required (tasks), DISCRIMINATING (review round 2, fix 2):
stage an `Authenticated` route naming provider `idp-a`, start it, swap its
pipeline through the internal constructors with a replacement definition
naming provider `idp-b`, and prove an `idp-a` carrier still executes after
the swap (the swapped pipeline is gate-free; the managed plan is unchanged;
the controller dispatch check admits). The existing fail-closed Docker lane
stays green (CI-owned if not runnable locally — noted deferred-to-CI; it
does not prove swap parity, this regression does).

## Affected crates

- `camel-core` (only): `route_compiler_ext.rs` (classify + gate wiring +
  enforcement parameter), `route_security.rs` (gate processor), rustdoc on
  both public methods, tests. `camel-auth` and `camel-api` are consumed
  as-is (both already dependencies; no API additions — `RouteSecurityPlan`
  is `Clone`, `enforce_dispatch` is public).

## Architecture boundaries

No port, adapter, or trait changes. The gate lives in the lifecycle
adapters layer; the decision logic stays in `camel-auth::enforce_dispatch`
(Services layer); plan types stay in `camel-api`. Hexagonal boundary test
(`hexagonal_architecture_boundaries_test`) must stay green.

## Rejected API alternatives (review round 1, fix 4)

1. **`pub(crate)` demotion of both methods** — removes a public capability
   with no replacement (ADR-0090: "a removal MUST NOT take away a
   capability"); breaks every embedder at compile time.
2. **New entry point returning `(pipeline, RouteSecurityPlan)` or a
   cannot-run-without-enforcement wrapper type** — the bare pipeline
   remains obtainable and invocable, so the insecure spelling survives;
   extra public surface; changing the return type breaks callers.
3. **Exporting the classifier only** — callers can forget to call it; the
   insecure default wins by omission (the exact failure mode under fix).
4. **Document-and-deny-misuse (rustdoc warning, keep behavior)** — a
   warning does not protect a user (ADR-0090 "deletion, not hiding"
   spirit); security enforcement cannot be advisory.

Chosen: keep both public signatures; make their pipelines enforce. The
secure spelling replaces the insecure one under the same names.

## Compatibility classification (ADR-0090)

**Source-compatible, behavior-tightened (non-breaking at the API surface).**
No public item is removed, renamed, or re-signed — existing callers compile
unchanged. The behavioral change is the security fix itself: for
security-declared routes the returned pipeline now denies carrier-less or
foreign-carrier exchanges (previously: steps ran unguarded), and a
definition the managed path already rejects at classification (e.g.
authenticator declared, provider unresolvable) now fails the embedding
compile with the same route-naming error instead of compiling an unguarded
pipeline. Previously accepted INSECURE compilations can fail — that is the
point, and it matches ADR-0061's fail-closed mandate ("missing wiring never
degrades to Public"). ADR-0103 decision 8 is respected: this is dispatch
authentication enforcement, not a host-profile claim. No removal, no
tombstone, no kept-surfaces register entry.

## Rustdoc requirement (review round 1, fix 4)

Both public methods (`route_controller.rs:928/:936`) get rustdoc stating:
the returned pipeline enforces the route's dispatch plan (fail-closed);
non-consumer routes compile without a carrier requirement; a classification
failure fails the compile naming the route.

## Master mirror items (docs/ADRs are read-only for this mission)

1. CONTEXT-MAP.md / GLOSSARY.md — if "dispatch gate" is named there, add
   the public embedding compile path to the enforcement surface list.
2. bd follow-up (discovered-from rc-4y3th, filed only if the holistic
   review flags it): managed hot-reload plan/pipeline co-evolution
   (swap replaces processor without refreshing the managed plan) — noted
   during review round 1, out of scope here.

## Phases

Single phase (one coherent slice: classify + gate + proof tests).
