# Tasks: intercept-dynamic-sends

## camel-core: resolver factory

### Task 1.1: Resolver honors InterceptRules + thread ctx.intercept through all six call sites

**Files:**
- `crates/camel-core/src/lifecycle/adapters/endpoint_resolver_factory.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/routing.rs` (modified — six
  call sites gain the 4th argument; the lib cannot compile without this, so it
  is part of THIS task's green checkpoint)

**Steps:**
1. Add a fourth parameter `intercept: crate::intercept::InterceptRules` to
   `make_endpoint_resolver` (moved into the closure). Update the doc comment:
   describe the intercept consult (before `parse_uri`), fix the stale
   "step_resolution.rs" caller reference to
   `step_compilers/routing.rs`, and document the two rule behaviors.
2. At the top of the closure body, before `parse_uri`: compute
   `let effective: &str = match intercept.lookup(uri) { ... }`:
   - `Some(InterceptAction::SkipTo { uri: target })` → `target.as_str()`
     (single lookup: do NOT re-consult the rules for the substituted
     target).
   - `Some(InterceptAction::DivertCopyTo { .. })` → compute
     `let redacted = camel_api::redact::redact_url_fail_closed(uri);`
     and build the message String BEFORE constructing the processor (the
     processor cannot borrow the closure's `&str`): return
     `Some(BoxProcessor::from_fn(...))` moving an owned
     `Err(CamelError::RouteError(format!(
     "DivertCopyTo interception is not supported for dynamic sends (URI: {});
     use a static to step or a SkipTo rule", redacted)))` out of `call` —
     the raw `uri` is used for `lookup` only, never rendered; keep
     `poll_ready` semantics of `from_fn` (always ready).
   - `None` → `uri` unchanged.
   Then pass `effective` explicitly to BOTH `parse_uri(effective)` and
   `component.create_endpoint(effective, ...)` (single substitution point;
   the rest of the path is unchanged).
3. Update the three existing in-file tests' `make_endpoint_resolver(...)`
   call sites (`counting_resolver`, `make_endpoint_resolver_unknown_scheme_returns_none`)
   to pass `crate::intercept::InterceptRules::default()` as the 4th arg.
4. `use` the `InterceptAction` variant path per ADR-0091 (locally-scoped
   import or qualified path; no glob imports).
5. At each of the six `make_endpoint_resolver(...)` call sites in
   routing.rs (lines ~34, ~77, ~96, ~130, ~148, ~196), add the fourth
   argument `ctx.intercept.clone()` (the rules freeze before first route
   registration, so the compile-time clone is stable for the pipeline's
   lifetime). No other routing.rs logic changes.

**Tests:** (add to the existing `mod tests`; stubs `TwoSchemeContext`,
`StubComponent`, `StubEndpoint`, `CountingMetrics` already exist there)
- `resolver_substitutes_skip_target_before_scheme_resolution`:
  setup rules `("kafka:x", SkipTo "mock:z")` via
  `InterceptRules::new(...)` (mock target validates); `TwoSchemeContext`
  resolves only `direct`/`mock`. Act: `resolver("kafka:x")`. Assert
  `is_some()` — proves substitution happened before scheme resolution
  (`kafka` is unregistered, so a miss here means no substitution); the
  counted `camel.core.endpoints_created_total` has `component=mock`, not
  `component=kafka`. (The recursion/no-relookup property is pinned by the
  integration test `skip_substitution_is_single_lookup_without_recursion`,
  Task 2.2 — a one-rule fixture cannot distinguish it.)
- `resolver_skip_target_resolution_failure_follows_pipeline_policy`:
  same context; build rules with the crate-internal test seam
  `InterceptRules::unvalidated(vec![InterceptRule { uri: "direct:one".into(),
  action: InterceptAction::SkipTo { uri: "kafka:missing".into() } }])`
  (in-file `mod tests` is crate-internal; `new` would reject the non-mock
  target — `unvalidated` exists for exactly this, intercept.rs:67-77). Act:
  `resolver("direct:one")`. Assert `is_none()` (the target's failure
  surfaces as the resolver's existing `None`, which the endpoint pipeline
  renders per the step's `ignore_invalid_endpoints` policy; no fallback to
  `direct:one`).
- `resolver_returns_deterministic_error_processor_for_divert_rule`:
  rules `("seda:out", DivertCopyTo "mock:tap")`. Act:
  `resolver("seda:out")` → assert `is_some()`; `poll_ready` → ready;
  `call` a minimal exchange. Assert `Err` with
  `CamelError::RouteError(text)` where `text` contains
  "DivertCopyTo" and "seda:out", and does NOT contain "mock:tap" (no
  copy target resolution happened).
- `resolver_divert_error_renders_uri_only_through_fail_closed_redactor`:
  rules `("seda:out?password=s3cret", DivertCopyTo "mock:tap")`. Act:
  `resolver("seda:out?password=s3cret")`, then `call`. Assert the error
  text contains `seda:out?[redacted]` (the fail-closed redactor drops the
  whole query and appends its sentinel, redact.rs:235-245,280-285) and
  does NOT contain `s3cret`.
- `resolver_without_matching_rule_is_unchanged`:
  rules `("other:uri", SkipTo "mock:z")`. Act: `resolver("direct:one")`.
  Assert `is_some()` and the recorded counter is `component=direct`
  exactly once (existing rc-haik behavior intact).
- command: `CARGO_TARGET_DIR=/home/shared/tmp/intercept-dynamic-sends/target cargo test -p camel-core --lib endpoint_resolver_factory`
- expected: the added 4th param + Step 5 arg edits compile the whole lib
  (both files in one commit); all listed tests green after.

**Acceptance:**
- `cargo test -p camel-core --lib endpoint_resolver_factory` exits 0 with the 4 existing tests plus the 5 new tests (9 total) green
- `cargo test -p camel-core --test route_interception_test` exits 0 (24 passed, 0 failed — static behavior unchanged)
- `grep -c "ctx.intercept.clone()" crates/camel-core/src/lifecycle/adapters/step_compilers/routing.rs` prints 6
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0
- `cargo fmt --check -p camel-core` exits 0
- no `unwrap()` introduced (`cargo xtask lint-unwrap` exits 0)

- [x] 1.1

## camel-core: routing compilers verified

### Task 2.1: Verify the six resolver constructions route the frozen rules

**Files:**
- `crates/camel-core/src/lifecycle/adapters/step_compilers/routing.rs` (verify-only —
  the argument edits landed in Task 1.1)

**Steps:**
1. Confirm each of the six `make_endpoint_resolver(...)` call sites passes
   `ctx.intercept.clone()` as the 4th argument and no site was missed:
   `grep -c "ctx.intercept.clone()" crates/camel-core/src/lifecycle/adapters/step_compilers/routing.rs` prints 6.
2. Run the pinned suites; nothing else changes in this task.

**Tests:**
- none new (Task 2.2 owns the behavioral proof); existing suites must
  stay green: `cargo test -p camel-core --test route_interception_test`
  (baseline 24 passed) and `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` (baseline 33 passed).

**Acceptance:**
- `cargo check -p camel-core` exits 0
- `cargo test -p camel-core --test route_interception_test` exits 0 (24 passed, 0 failed)
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` exits 0 (33 passed, 0 failed)
- `grep -c "ctx.intercept.clone()" crates/camel-core/src/lifecycle/adapters/step_compilers/routing.rs` prints 6

- [x] 2.1

### Task 2.2: Dynamic-send interception integration tests

**Files:**
- `crates/camel-core/tests/route_interception/dynamic_sends.rs` (new)
- `crates/camel-core/tests/route_interception_test.rs` (modified — add
  `#[path = "route_interception/dynamic_sends.rs"] mod dynamic_sends;`
  alongside the existing module wires)

**Steps:**
1. In `dynamic_sends.rs`, define a file-local stub language following the
   impl shape of `TestMutLang` in `tests/runtime_commands_test.rs`:
   `struct HeaderUriLang;` implementing `camel_language_api::Language`
   (`name()` → `"header-uri"`); `create_expression` returns a boxed
   read-only `Expression` whose
   `async fn evaluate(&self, exchange: &Exchange) -> Result<Value, LanguageError>`
   returns the exchange header `target-uri` when present (String value),
   else the source script as `Value::String`. `create_predicate` and
   `create_mutating_expression` return eval errors (unused).
2. Add helpers mirroring `common.rs` patterns (import `common` via
   `super::common`): a `boot ctx` that registers mock/direct/seda (reuse
   `common::boot_context_with_intercept`) plus
   `ctx.register_language("header-uri", Box::new(HeaderUriLang))`, a
   builder for `LanguageExpressionDef { language: "header-uri", source }`,
   and a `send_exch` helper driving an exchange through `direct:in` for a
   route `RouteDefinition::new("direct:in", steps)` added to the context
   and started, asserting delivery via the shared `MockComponent` handle
   (`common::boot_context_with_intercept` returns it) with
   `TEST_TIMEOUT`-bounded waits.
   `HeaderUriLang`'s expression is ONE-SHOT: it returns the `target-uri`
   header value on its first `evaluate` call and `Value::Null` thereafter.
   This matters for `DeclarativeDynamicRouter`, which re-evaluates the
   expression every iteration and errors on repeated destinations
   (dynamic_router.rs:71-102) — a sticky header would trip that guard even
   when the unresolved destination was legitimately skipped. Single-eval
   steps (recipient list, routing slip) are unaffected. Each test sends
   exactly ONE exchange per context.
   SEDA DRAIN: `seda:out`'s default send is InOnly — the producer can
   return after enqueue, before a consumer-side delivery lands
   (camel-component-seda/src/lib.rs:290-302,1312-1317,1480-1482). The
   `send_exch` helper therefore settles AFTER the send and BEFORE any
   sink assertion, using the register-before-check pattern from
   `camel-cli/src/commands/test/runner.rs:478-502` (idle() returns
   `&Notify`; `notify_waiters` stores no permit, so registration must
   precede the count read — `idle().notified()` alone misses an
   already-drained send). Bind the gauge ONCE before the loop:
   `let gauge = ctx.in_flight_gauge();` (`in_flight_gauge()` returns an
   `Arc`; binding it keeps the value alive for `pin!` and avoids E0716).
   Each `loop` iteration checks the `TEST_TIMEOUT` deadline FIRST, then
   creates and enables a FRESH notification
   (`let mut idle = std::pin::pin!(gauge.idle().notified());
   idle.as_mut().enable();`), returns when `gauge.total() == 0`, and
   otherwise `tokio::select!`s on `&mut idle` against
   `tokio::time::sleep_until(deadline)` — a completed `Notified` is
   never reused, so a new notification is created on every iteration.
   The single accepted exchange always drains, so expect the loop to
   exit (context.rs:768-785). Only then are `mock:out == 0` counts and
   notify-signal elapse assertions sound (they prove no DELIVERY occurred,
   not that no endpoint was created).
3. Write the tests listed below. Each routes from `direct:in` through one
   dynamic step, with the runtime URI supplied per-exchange via the
   `target-uri` header (proves send-time evaluation through the real
   language → resolver path).
4. Run the suite. Expected RED on baseline (rules never affect dynamic
   sends on blessed-HEAD): `recipient_list_dynamic_skip_routes_to_mock_target`,
   `routing_slip_dynamic_skip_routes_to_mock_target`,
   `dynamic_router_dynamic_skip_routes_to_mock_target`,
   `skip_substitution_is_single_lookup_without_recursion`,
   `unresolvable_dynamic_skip_target_fails_send_when_endpoints_required`,
   `unresolvable_dynamic_skip_target_skipped_when_step_tolerates_invalid`,
   `recipient_list_sole_dynamic_divert_fails_deterministically`,
   `recipient_list_mixed_dynamic_divert_tolerated_when_stop_on_exception_false`,
   `recipient_list_mixed_dynamic_divert_fails_fast_when_stop_on_exception_true`,
   `dynamic_divert_error_renders_uri_only_through_fail_closed_redactor`.
   Regression controls that must pass on BOTH baseline and post-change:
   `non_matching_dynamic_uri_is_unaffected`,
   `enrich_is_not_an_intercepted_send_point`,
   `to_layered_under_dynamic_rule_scope_unchanged`.

**Tests:** (all in `route_interception_test` binary)
- `recipient_list_dynamic_skip_routes_to_mock_target`:
  rules `("seda:out", SkipTo "mock:z")`; route `direct:in` →
  `DeclarativeRecipientList { expression: header-uri "unused", delimiter: ",", parallel: false, parallel_limit: None, stop_on_exception: false, aggregation: "original" }`;
  ALSO register+start the real-endpoint route `from seda:out → To("mock:out")`
  and await its consumer activation (seda_startup_activation.rs pattern) —
  `mock:out` is the proof sink: without the rule the exchange would reach
  it through the seda consumer. Exchange header `target-uri = "seda:out"`.
  Act: send one exchange. Assert `mock:z` recorded exactly 1 message and
  `mock:out` recorded 0 — no delivery to the real endpoint occurred.
  (Post-send settle: the helper's register-before-check gauge drain from
  Step 2 runs before the `mock:out == 0` check, so a still-queued seda
  exchange cannot land after the assertion; the zero count proves no
  delivery occurred.)
- `routing_slip_dynamic_skip_routes_to_mock_target`:
  same rule + same seda→mock:out consumer route;
  `DeclarativeRoutingSlip { expression: header-uri, uri_delimiter: ",", cache_size: 8, ignore_invalid_endpoints: false }`;
  header `target-uri = "seda:out"`. Assert `mock:z` 1, `mock:out` 0.
- `dynamic_router_dynamic_skip_routes_to_mock_target`:
  same rule + same seda→mock:out consumer route;
  `DeclarativeDynamicRouter { expression: header-uri (one-shot), uri_delimiter: ",", cache_size: 8, ignore_invalid_endpoints: false, max_iterations: 3 }`;
  header `target-uri = "seda:out"`. Act: send one exchange. Assert the
  send returns `Ok` AND `mock:z` 1, `mock:out` 0 (one-shot expression
  terminates the router after the first destination; no repeated-
  destination error).
- `non_matching_dynamic_uri_is_unaffected`:
  same rule; routing slip; a second route `direct:real → To("mock:out")`
  is registered; header `target-uri = "direct:real"` (matches the blessed
  scenario's GIVEN). Assert `mock:out` 1 and `mock:z` 0.
- `skip_substitution_is_single_lookup_without_recursion`:
  rules `("seda:out", SkipTo "mock:a"), ("mock:a", SkipTo "mock:b")`;
  recipient list; header `target-uri = "seda:out"`. Assert `mock:a` 1,
  `mock:b` 0.
- `unresolvable_dynamic_skip_target_fails_send_when_endpoints_required`:
  boot a context WITHOUT the mock component (register seda+direct only,
  language registered); rules `("seda:out", SkipTo "mock:z")`; recipient
  list (hardcodes `ignore_invalid_endpoints: false`). Delivery proof:
  register+start a seda consumer route `from seda:out → To("rec:sink")`
  where `rec` is `support.rs` `StubComponent::new("rec", producer)` whose
  producer signals a `tokio::sync::Notify` on every call (EventRealSvc
  pattern, support.rs:168); await consumer activation first (pattern:
  `seda_startup_activation.rs`). Assert the send returns
  `Err(CamelError::ProcessorError(text))` where `text` starts with
  `Invalid endpoint: seda:out` (the pipeline renders the redacted request
  URI on the required-target failure — no `?` in the URI, so the
  redaction is the identity here), and
  `tokio::time::timeout(common::TEST_TIMEOUT, notify.notified())`
  elapses — the consumer never received a delivery (no fallback to the
  original URI).
- `unresolvable_dynamic_skip_target_skipped_when_step_tolerates_invalid`:
  same mock-less context + rule + seda→rec:sink notify consumer;
  `DeclarativeDynamicRouter` with `ignore_invalid_endpoints: true` and
  the one-shot expression; header `target-uri = "seda:out"`. Assert the
  send returns `Ok` (destination skipped per policy; one-shot expression
  prevents the repeated-destination error) and the notify signal elapses
  within `TEST_TIMEOUT` — no delivery (no fallback to the original URI).
- `enrich_is_not_an_intercepted_send_point`:
  rules `("direct:feed", SkipTo "mock:z")`; route `direct:in` →
  `BuilderStep::Enrich { uri: "direct:feed".into(), strategy: None, timeout_ms: None }`
  followed by `To("mock:out".into())`; ALSO register the enrichment source
  route `direct:feed → To("mock:feed")` so `mock:feed` proves the enrich
  producer was actually called. Assert compile succeeds, `mock:feed` 1,
  `mock:out` 1, and `mock:z` 0.
- `recipient_list_sole_dynamic_divert_fails_deterministically`:
  rules `("seda:out", DivertCopyTo "mock:tap")`; recipient list
  `stop_on_exception: false` (sole recipient ⇒ zero-success guard); ALSO
  register+start the real-endpoint notify recorder route
  `from seda:out → To("rec:sink")` (StubComponent + Notify, as in the
  unresolvable tests) with activation awaited. Assert send returns `Err`;
  error text contains "DivertCopyTo" and `seda:out`; `mock:tap` 0; the
  notify signal elapses within `TEST_TIMEOUT` (the real endpoint was
  never called).
- `recipient_list_mixed_dynamic_divert_tolerated_when_stop_on_exception_false`:
  same rule + same seda→rec:sink notify recorder; recipient list with
  header `target-uri = "seda:out,direct:ok"`, `stop_on_exception: false`;
  a second route `direct:ok → To("mock:ok")` is registered. Assert send
  returns `Ok`, `mock:ok` 1, `mock:tap` 0, notify signal elapses (the
  divert-matched URI never reached the real endpoint).
- `recipient_list_mixed_dynamic_divert_fails_fast_when_stop_on_exception_true`:
  same setup with `stop_on_exception: true`. Assert send returns `Err`
  whose text contains "DivertCopyTo" (divert recipient is the only failing
  one); `mock:ok` is 0 — with `parallel: false` and the divert URI FIRST
  in the recipient list, fail-fast returns before `direct:ok` is called
  (recipient_list.rs:173-191); `mock:tap` 0; notify signal elapses.
- `dynamic_divert_error_renders_uri_only_through_fail_closed_redactor`:
  rules `("seda:out?password=s3cret", DivertCopyTo "mock:tap")`; routing
  slip `ignore_invalid_endpoints: false`; header
  `target-uri = "seda:out?password=s3cret"`. Assert the returned error
  text contains `seda:out?[redacted]` (fail-closed redactor drops the
  whole query and appends the sentinel, redact.rs:235-245,280-285) and
  does NOT contain `s3cret`; `mock:tap` 0.
- `to_layered_under_dynamic_rule_scope_unchanged`:
  rules `("seda:out", DivertCopyTo "mock:tap")`; a route with
  `BuilderStep::LayeredTo { uri: "seda:out", factory }` (reuse the layer
  factory pattern from `endpoints.rs` `layered_to_rejects_divert_interception`
  test at `crates/camel-core/src/lifecycle/adapters/step_compilers/endpoints.rs:1186`)
  still fails route-add at COMPILE time with the existing RouteError —
  static behavior unchanged (regression fence).
- command: `CARGO_TARGET_DIR=/home/shared/tmp/intercept-dynamic-sends/target cargo test -p camel-core --test route_interception_test dynamic_sends`
- expected: per Step 4's list — the 10 dynamic tests RED on blessed-HEAD
  and GREEN after Tasks 1.1; the 3 regression controls pass on BOTH
  (they pin existing behavior).

**Acceptance:**
- `cargo test -p camel-core --test route_interception_test` exits 0: 24 baseline + 13 new = 37 passed, 0 failed
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0
- `cargo fmt --check -p camel-core` exits 0
- `cargo xtask lint-unwrap` exits 0 (no new unwrap in tests either — use
  `expect("reason")` with messages, matching suite conventions)

- [x] 2.2

## camel-core: docs + gate evidence

### Task 3.1: CONTEXT.md scope sentence + evidence to park/bd (NOT the change dir)

**Files:**
- `crates/camel-core/CONTEXT.md` (modified)

**Steps:**
1. In `crates/camel-core/CONTEXT.md`, extend the
   **CompilationContext.intercept** entry (the paragraph ending "…
   `SkipTo` rewrites the producer URI before endpoint resolution and
   `DivertCopyTo` composes the copy stage."): append one sentence —
   "Dynamic resolver sends (`DynamicRouter`, `RoutingSlip`,
   `RecipientList` and their declarative forms) match the same frozen
   rules at send time inside the compiled endpoint resolver: `SkipTo`
   substitutes the resolved URI (single lookup, no recursion), and
   `DivertCopyTo` on a dynamic send fails that send with a deterministic
   redacted error instead of composing a copy stage." Do not touch other
   entries; keep the `_Avoid_` line unchanged.
2. Evidence does NOT go into the change directory: any file added under
   `openspec/changes/intercept-dynamic-sends/` after the plan bless
   changes the bless hash (hash-artifacts hashes the whole change dir,
   scripts/xtask/src/main.rs:9334-9369) and invalidates the plan gate.
   Instead, record in the mission park JSON (fleet inbox) and the bd
   close note: baseline counts from the ISOLATED baseline run executed
   BEFORE implementation (route_interception_test 24 passed /
   hexagonal_architecture_boundaries_test 33 passed, this session,
   pre-implementation), final counts (37 / 33 expected), the exact gate
   commands with exit codes, and the before/after note that static tests
   were not modified (git diff of `tests/route_interception/` shows only
   the new `dynamic_sends.rs` + one module wire in
   `route_interception_test.rs`).

**Tests:**
- none (documentation + evidence only)

**Acceptance:**
- `crates/camel-core/CONTEXT.md` contains the new sentence and `git diff --stat` shows only the one paragraph touched in that file
- NO new file exists under `openspec/changes/intercept-dynamic-sends/` after the plan bless (`git status --short openspec/changes/intercept-dynamic-sends` shows only the CONTEXT.md-adjacent untouched change dir)
- `openspec validate intercept-dynamic-sends --type change --json` exits 0 with `valid: true` (run from the worktree root)
- no `docs/**`, `.github/**`, `flake.nix`, or ADR files modified

- [x] 3.1
