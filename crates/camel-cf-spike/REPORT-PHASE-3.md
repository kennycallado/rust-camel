# Phase III: declared execution requirements (issue #77)

Status: **experimental**. This is an architecture decision plus a patch set, not another feasibility study. Phase I and II are in `REPORT.md` and `REPORT-PHASE-2.md`. Everything below was run locally (native tests, `wasm32-unknown-unknown` checks, local workerd under `wrangler dev --local`); nothing was deployed.

Evidence label: **[RUN]** = measured here, **[CODE]** = read from the code, **[GAP]** = not done.

## 1. Decision

1. **Requirements are declared where a processor is built, in a neutral vocabulary owned by `camel-api`.** `camel-api` gains `capability` (`Capability`, `Requirements`, `CapabilityError`) and `ClassifiedProcessor`. There is no `camel-api -> camel-core` edge: `camel-core` owns only the walk over `BuilderStep` and the host `ExecutionProfile`.
2. **`Unknown` is the default and is not "needs nothing".** `Requirements::{Unknown, Declared(set)}`; `Declared(empty)` is an explicit claim by the constructor. `Unknown` absorbs under union.
3. **`OpaqueProcessor` is unchanged** (public tuple struct; it means *unknown*). The smallest compatible representation was a sibling type plus one new variant, see section 2.
4. **Restricted profiles are allowlists**, for capabilities **and for components**. `ExecutionProfile::restricted` provides no capability and allows no producer scheme and no consumer scheme; a capability added later is unavailable until a host provides it. Consumer (`from`) and producer (`to`, hooks, DLC...) schemes are separate lists, so serving `http:` ingress does not allow `http:` egress. `native()` stays open-world and accepts everything, so native behaviour is unchanged.
5. **The Worker profile rejects what nobody classified**: closures, `bean:`, custom languages, named strategies, layers. It does not try to support them.
6. **State has three levels** (`InstanceLocalState`, `SharedState`, `DurableState`). A deployment can accept the first on its own; accepting it never provides the other two.
7. **The branch mode is chosen by the host**, carried as a task-local, never inferred from the ambient Tokio runtime.
8. **The capability error stays typed** from the walk to the caller of `add_route_definition` (`CamelError::Capability`).

## 2. Representation: what was evaluated

| Option | Verdict |
|---|---|
| Add a field to `OpaqueProcessor(pub BoxProcessor)` | Rejected. It is a public tuple struct with 105 construction/pattern sites; changing it breaks every one of them. |
| Re-use `OpaqueProcessor` and keep a side table in `RouteDefinition` keyed by step index | Rejected. Indices shift under nesting/rewriting; classification would be separated from the processor it describes. |
| **`ClassifiedProcessor { processor, requirements }` + `BuilderStep::Classified`** | **Chosen.** Additive; `Processor(OpaqueProcessor)` keeps its meaning (unknown); `Classified` compiles through the same arm. Cost: every exhaustive `match` on `BuilderStep` gained one arm (4 in non-test code, all compile-checked). |
| Put `Requirements` in `camel-core` | Rejected. The builder and the DSL would depend on core for a vocabulary, and `camel-api` types (`SplitterConfig`) need to carry it. |

Two more places hold code the walk cannot see inside, and got a declared carrier instead of a new step type (a classified constructor, `SplitterConfig::body_lines()`/`body_json_array()`, lets the Rust builder use the same built-in splitters the DSL does):

- `RouteDefinition::extension_requirements` (default `Unknown`) for error-handler policy matchers, `on_steps` pipelines and a pre-resolved circuit-breaker fallback, which are not `BuilderStep`s. `with_error_handler` (and `with_circuit_breaker` with a fallback processor) reset it to `Unknown`, so a declaration cannot go stale when the handler is replaced; the DSL declares after setting the handler.
- `SplitterConfig::expression_requirements` (default `Unknown`) for the split expression closure. A new field on a public struct; no struct literal exists outside the type's own file **[CODE]**, but it is technically a source break for external literal construction.

## 3. Extension-point audit

| Extension point | Source of the code | Where it is classified | Worker profile |
|---|---|---|---|
| `BuilderStep::Processor(OpaqueProcessor)` | any | nowhere: **Unknown** | rejected |
| `BuilderStep::Classified` from DSL lowering (set_body/header literal, log, marshal, unmarshal, convert_body_to, stream_cache, content negotiation, throw) | camel-dsl | at construction (`ClassifiedProcessor::pure`) | accepted |
| protobuf `unmarshal`, `marshal` and response `marshal` | camel-dsl | `data_format_requirements` -> **Unknown** in both directions (descriptors load through unclassified code) | rejected |
| Builder `set_header`, literal `set_body`, `marshal`, `unmarshal`, `convert_body_to`, `stream_cache` | camel-builder | at construction (pure) | accepted |
| Builder `process(closure)`, `process_fn`, `map_body`, `set_body_fn`, `set_header_fn` | user code | **Unknown**; `process_classified(proc, reqs)` lets the author vouch | rejected unless vouched |
| `Filter`/`Choice`/`DoTry` predicate closures, `LoopMode::While`, programmatic `Split`/`StreamSplit`/`RecipientList`/`DynamicRouter`/`RoutingSlip` expressions | user code | **Unknown** | rejected |
| DSL built-in splitters (`body_lines`, `body_json_array`) | camel-dsl | `SplitterConfig::body_lines()` / `body_json_array()`; the claim is bound to that expression and lapses to Unknown if `expression` is replaced | accepted |
| `AggregationStrategy::Custom`, `MulticastStrategy::Custom`, custom aggregate completion/correlation | user code | **Unknown** | rejected |
| `Layered`/`LayeredTo` (`LayerFactory`) | user code | **Unknown** | rejected |
| `bean:` | host registry | `ExecutionProfile::classify_extension(Bean, name, reqs)`; unnamed -> Unknown | rejected unless the host classifies it |
| Message and key expressions of `log`, `throw`, `aggregate` correlation and completion predicates | host registry | go through the same language classification as every other expression | as languages |
| Languages other than simple/jsonpath/xpath | host registry | pure: simple (+`WallClock` for `date:`), jsonpath, xpath; `BlockingExecution`: rhai, js, javascript, minijinja; any other name -> `classify_extension(Language, name, reqs)` | rejected unless classified |
| Named `enrich`/`poll_enrich` strategy | host registry | `classify_extension(Strategy, name, reqs)` | rejected unless classified |
| Error-handler matchers / `on_steps` / breaker fallback | camel-dsl, camel-builder | `RouteDefinition::extension_requirements`; DSL declares (none, or the union of its `on_steps`), Rust builder leaves Unknown | accepted from YAML, rejected from the Rust builder |
| Security policy and authenticator (`with_security_policy`, `with_security_authenticator`) | camel-dsl (built-in `roles`/`scopes` policies) + the host (the authenticator, `ref`/`wasm`/`permission` policies) | folded into `extension_requirements`; both setters reset it to Unknown; the DSL declares the built-in policy as needing nothing and takes the authenticator's needs from `SecurityCompileContext::with_authenticator_requirements` (default Unknown); registry-resolved policies stay Unknown | accepted when the host declares its authenticator (the gateway does); rejected otherwise |
| Global error handler (controller level) | host | `Requirements::Unknown` is passed today; checked only for routes that have no handler of their own | rejected if it has policies and a route relies on it |
| Endpoint schemes (`from`, `to`, `wire_tap`, `enrich`, DLC, `handled_by`, unit-of-work hooks) | any | `with_consumer_schemes` / `with_component_schemes`; a restricted profile allows none by default | only `http:` in, `cfbinding:` out |

The walk over `BuilderStep` has no catch-all arm **[CODE]**: a new variant does not compile until it is classified. A table-driven test (`extension_point_audit`) pins each "rejected" row **[RUN]**.

## 4. State

`Capability::{InstanceLocalState, SharedState, DurableState}` replace the single "shared state" bit.

| Step | Needs |
|---|---|
| `sampling`, `load_balance` (non-random), `throttle`, circuit breaker | `InstanceLocalState` |
| `aggregate`, `resequence`, `idempotent_consumer`, `claim_check`, `cache*` | `SharedState` (+ `BackgroundTasks` for aggregate/resequence, `WallClock` for cache) |
| (none today) | `DurableState` |

`single_thread_cooperative()` provides clocks, `AsyncSleep` and `ParallelBranches` only. `accepting_instance_state()` adds exactly `InstanceLocalState`. The Worker deployment opts in with `INSTANCE_LOCAL_STATE=accept` (no longer implicit). Tests: `accepting_instance_state_does_not_enable_shared_or_durable_state` (core), `the_worker_profile_does_not_accept_instance_state_by_default` (gateway) **[RUN]**.

Behaviour change in the spike: in Phase II the `throttle` variant enabled `SharedState`, which was wrong for a per-isolate token bucket. It now needs `InstanceLocalState` and fails to load without the opt-in.

## 5. Branch mode

`camel_api::branch_concurrency::BranchConcurrency { Tasks (default), Cooperative }`, installed by the host through `ExecutionProfile::with_branch_concurrency` and carried to the EIPs as a task-local by a wrapper around the compiled pipeline. The wrapper is only applied when the mode is not the default, so native pipelines are not wrapped **[CODE]**. `single_thread_cooperative()` selects `Cooperative`.

A task-local does not cross `tokio::spawn`, so every pipeline that runs in a task of its own needs its own scope. `scope_branch_mode` is applied to: the route pipeline on registration (`build_managed_route`) and on compilation (`compile_route_impl`, which also serves hot-reload and dry-run), the aggregate-split pre and post pipelines, and the resequencer continuation. The registration path and the aggregate-split post pipeline are pinned by tests that fail without the wrapper (`registration_installs_the_hosts_branch_mode`, `aggregate_split_post_pipeline_carries_the_hosts_branch_mode`) **[RUN]**; the aggregate-split pre pipeline and the resequencer continuation use the same one-line wrapper but have **no test of their own** **[CODE]**. `wire_tap` and other detached tasks are not scoped; they need `DetachedTasks`, which the Worker profile does not provide.

Contract, tested in both modes by `camel-processor/tests/cooperative_branches.rs` **[RUN]**:

| | Tasks | Cooperative |
|---|---|---|
| Without a Tokio runtime | typed `ProcessorError` naming the mode (was: panic at first spawn) | works |
| Inside a Tokio runtime | spawned tasks | still cooperative (the host chose it) |
| Task-locals (cancel token, block session) | not inherited | inherited |
| Branch panic | contained, failed branch with its index | contained, same |
| Result order | split, multicast: aggregate follows branch index; recipient list: completion order | same, per EIP |
| Early termination | split, multicast: after a Stop, unstarted branches are skipped by the pre-start gate, running ones finish, lowest index wins; a failed branch does not close the gate. Recipient list: with `stop_on_exception` the first error returns and the rest are aborted/dropped | same, per EIP |
| Drop of the run future | branches cancelled | branches dropped |

**Two native defects found while writing the panic test** (fixed in the same commit, and a native behaviour change):

- `split` parallel: a panic in a spawned branch was dropped with its `JoinError` and the split **completed successfully without that fragment**. It is now a failed branch (`split branch N panicked`), as multicast already did (bd rc-f88o).
- `recipient_list` parallel: Tasks mode handled the panic as a `JoinError`; cooperative mode would have unwound through the caller. Both now go through one `call_recipient` that contains it. **Native behaviour change:** with `stop_on_exception=true` a panicking recipient now triggers the same early return and `abort_all` as an error (before, it was recorded and the others kept running); the error text lost the `JoinError` suffix and the `is_panic` arm was removed as unreachable. Tests: `a_panicking_recipient_is_contained_in_both_modes`.

## 6. Clock

- The JavaScript backend (`gloo-timers`, `web-time`, and the `getrandom/wasm_js`, `uuid/rng-getrandom` target dependencies) is now selected by `all(target_arch = "wasm32", target_os = "unknown")`. `wasm32-wasip1/p2` keep std/Tokio and drop those dependencies: `cargo tree -p camel-api --target wasm32-wasip2` lists none of `gloo-timers`, `web-time`, `wasm-bindgen-futures`; `wasm32-unknown-unknown` lists all three **[RUN]**. `cargo check -p camel-api --target wasm32-wasip2` passes **[RUN]**.
- `sleep(ZERO)` is ready at once (as Tokio's). Durations beyond `setTimeout`'s signed 32-bit limit (24.8 days) are split into chunks instead of firing immediately; `Duration::MAX` never completes. The chunking is a pure function tested natively (4 tests) **[RUN]**.
- `timeout` polls the future first (same as Tokio). Dropping a sleep clears the timer: the oneshot cancellation is selected against every chunk.
- Workerd: `probes/clock.mjs`: a route that sleeps 4,000,000,000 ms stays pending until the client aborts (an unchunked timer answers immediately); the isolate keeps serving afterwards. 3/3 **[RUN]** (`evidence/phase3/clock.out`).
- **[GAP]** A zero delay is rejected at load by the DSL (`delay_ms must be > 0`), so the zero-duration path is only covered by reading the code and by the native chunk test, not by a workerd probe. `timeout` parity (ready future vs zero deadline) is by construction (`select` polls left first), not exercised in workerd.

## 7. Worker adapter

| Phase II finding | Change | Evidence |
|---|---|---|
| Global `Env` in a thread-local | Removed. Each request registers its `Env` in a `RequestScope` (RAII, removed on every exit path); the gateway puts the scope id in the exchange property `CamelCfRequestScope` (a client cannot set properties); the egress transport looks it up. A missing scope is `Cancelled`, never another request's `Env`. Binding existence is checked once at gateway build. | native test `the_request_scope_reaches_the_upstream_through_the_exchange`, 300-parallel probe |
| Abort listener leaked | `CallerGone` is a future that removes its listener in `Drop` | **[CODE]** only: the adapter is wasm-only |
| Authentication not cancellable | `handle` races authentication **and** pipeline against cancellation | native test with an authenticator that never answers |
| Body read not cancellable | the body read is raced against `CallerGone` in the adapter | **[CODE]** only |
| Unsupported response body returned an empty 200 | `Empty` is an empty body; `Stream` and unknown variants are a 500 with a diagnostic | unit tests |
| Same path, different methods | dispatch on path, then method (exact, then unrestricted, else 405 with `Allow`); duplicate (path, method) fails the build | 3 native tests |

## 8. Error projection

Reused: `camel_api::http_error_mapping::business_status` (default kind map), `error_projection::business_envelope`, `INTERNAL_ERROR_BODY_JSON`, and the native consumer's arms (`Unauthenticated` 401 + `WWW-Authenticate: Bearer`, `Unauthorized` 403, `ValidationError` 400 `validation_error`, `TypeConversionFailed` 500 `conversion_failed` per ADR-0096, 415, 406, `ConsumerStopping` 503). Specific to this host: 502/504 for cfbinding transport failures and 503 for an open breaker.

Known differences from the native consumer, on purpose: the catch-all 500 body is the shared JSON `INTERNAL_ERROR_BODY_JSON` where native sends plain text; the 403 and consumer-stopping 503 bodies are the same plain text as native but carry `content-type: text/plain` (native sends no content type); 499 (client closed) and 413/400 (request body) are JSON gateway errors. The route's `HttpErrorMapping` is applied to business errors as on native.

Visible changes from Phase II (all toward the native contract): invalid amount is now **400** `{"error":"INVALID_AMOUNT","kind":"invalid-argument"}` (the route's `kind` was `validation`, which the shared map sends to 500); malformed JSON in an authored `unmarshal` is **500** `conversion_failed` (it was 400; only the REST binding seam reclassifies to 400); 401 carries `WWW-Authenticate`.

## 9. Replay against current `main`

Base: `origin/main` = `9e7aca6c1` (v0.72.0; Phase II was cut from `6c201ce71`). The 11 library commits of Phase II were replayed with `cherry-pick -x`.

| Conflict | Resolution |
|---|---|
| `Cargo.lock` (twice) | took main's, regenerated with `cargo metadata`; one `chore(lock)` commit records the `gloo-timers`/`wasm-bindgen-futures` edges |
| `crates/camel-cli/tests/fixtures/default-deptree.txt` | took main's and re-added the two golden lines `camel-auth feature "remote"` and `camel-component-api feature "tls"` |
| `crates/camel-cf-spike/.dev.vars` blocked a cherry-pick | see below |

**History note.** `crates/camel-cf-spike/.dev.vars` (dummy local bearer tokens, git-ignored) had been committed by accident in `2f5950173` and is therefore in the pushed `spike/cf-workers-p2` branch. It was removed from the replayed history with `git filter-branch`; the pushed p2 branch still contains it. The tokens are the fixed dummies from `.dev.vars.example`, not secrets, but a force-push of p2 or a history note is worth considering.

The spike crate is one commit (`chore(spike): ...`). The Phase II code in it uses the API Phase III replaces (`Capability::OpaqueStep`, `ExecutionProfile::with`), so as a separate commit it did not build on top of the Phase III library commits; the replayed Phase II commit and the Phase III adapter fixes were therefore squashed. The Phase II-to-III diff of the spike is still `git diff spike/cf-workers-p2 -- crates/camel-cf-spike`.

## 10. Patch set

| # | Commit | Reviewable alone |
|---|---|---|
| 1-11 | Phase II library commits, replayed | as in Phase II |
| 12 | `feat(api): declared execution requirements and branch mode vocabulary` | additive, camel-api only |
| 13 | `fix(api): JS clock backend only on wasm32-unknown-unknown` | clock + Cargo target cfg |
| 14 | `feat(processor): host-selected branch mode; contain branch panics` | changes native split/recipient panic behaviour (section 5) |
| 15 | `feat(core): restricted execution profiles with declared requirements` | profile, walker, registration check, typed error; also adds the `BuilderStep::Classified` arm to every exhaustive `match` (builder, bundles, cli, integration-test) so this commit builds alone |
| 16 | `feat(dsl,builder): classify built-in lowerings at construction` | lowering + parity tests |
| 17 | `chore(spike): Worker gateway and cfbinding egress (not for merge)` | spike crate, probes, evidence, reports; squashed (see section 9) |

Every commit 12-17 was checked with `cargo check --all-targets` on the crates it touches (api, processor, core, dsl, builder, bundles, integration-test, config, component-http, cf-spike) and on `camel-cli` regular+exec; commit 15 initially failed on `camel-builder` (an exhaustive `match` fixed one commit later) and was repaired.

## 11. Defects found in Phase II (not on the list) and by review

- **Registration skipped the capability check.**

`add_route` (the registration path used by `CamelContext::add_route_definition`) never called the check; only `compile_route_definition` did. Fixed (`validate_capabilities` is called from both paths), pinned by `registration_returns_the_typed_capability_error`. The registration port is `DomainError`-typed and flattened every error to a string; `DomainError::Capability` now carries the typed error across it.
- **Branch mode lost on registration** (found by the `e_opus` review, Critical). The mode wrapper was only applied in `compile_route_impl`; `build_managed_route` (the `add_route` path) built its own pipeline and ran parallel EIPs as `Tasks`, while a hot-reload swap compiled cooperatively. One helper (`scope_branch_mode`) is now called from both; `registration_installs_the_hosts_branch_mode` runs a registered route on a thread with no runtime.
- **Language classification skipped `log`/`throw` messages and aggregate correlation/completion expressions.** Now walked.
- **Restricted profiles allowed every component** and ignored `from`/unit-of-work URIs. Now allowlists (section 1, point 4).
- **Stale `extension_requirements`** after replacing the error handler. Now reset.
- **Gateway** ignored the route's `HttpErrorMapping` and read only `httpMethodRestrict`; it now applies the mapping and reads `httpMethod` (`httpMethodRestrict` kept as an alias). The native consumer takes a **single** method and also matches REST path templates; a comma-separated list is a **Worker-only extension**, and path templates are rejected at load. An empty method (`httpMethod=`, `GET,`) is a load error, not "any method".
- **Second review round** (`e_opus`, 2 Important, 8 Minor), all addressed:
  - aggregate-split pre/post pipelines and the resequencer continuation ran without the branch mode (they run in spawned tasks): now wrapped;
  - the security policy and authenticator were never classified, so a restricted profile accepted them: now extension points (setters reset the declaration, the DSL declares, the host declares its authenticator);
  - `SplitterConfig::expression_requirements` could go stale if `expression` was reassigned: now private and bound to the expression it was claimed for;
  - recipient list: the endpoint's `Drop` now runs under `catch_unwind` and the `is_panic` arm is back as a guard for anything that still escapes;
  - gateway `httpMethod` parsing (see above); three tests strengthened (`a_routes_http_error_mapping_applies_to_business_errors` now goes through `Gateway::handle` with a `rest:` block and fails without the fix; overlap test asserts the message; new negative test for the global handler);
  - request-scope ids come from `crypto.getRandomValues` (via `getrandom`), not `Math.random`;
  - protobuf `marshal` is now Unknown like `unmarshal`.
- Unused public `intrinsic_requirements` removed (it dropped component needs); `Capability::ALL` is a slice with an ordinal test; global error handler is checked only for routes that rely on it; `gloo` sub-millisecond sleeps round up instead of to zero; `read_capped` distinguishes unreadable (400) from too large (413); request-scope ids are random, not sequential.

## 12. Regression results

All **[RUN]** on the final committed tree (six commits above `06b7c0532`), after the squash and both review rounds. Library gates: `cf2/gates6.sh`; lints and schema: `cf2/gates7.sh`.

| Gate | Result |
|---|---|
| `cargo fmt --check --all` | pass |
| clippy x4 (workspace all-features; kafka; `camel-cli`; `camel-cli` regular+exec), `-D warnings` | pass |
| `cargo xtask` lints (26: unwrap, glob-imports, unsafe-safety, missing-docs-ratchet, secrets, single-source, non-exhaustive, log-levels, log-redaction, cancel-tokens, test-sleep, no-free-port, no-raw-http-test-server, no-env-mutation-unguarded, unbounded-wait, ignore, publish-cycles, publish-registration, component-deps, bridge-versions, gate-forwarding, gate-parity, no-deprecated, context-citations, doc-links, metric-labels) + `schema --check` | pass |
| `lint-commits` (`xtask changelog --check --from 06b7c0532 --to HEAD`) | pass, 6 commits |
| `RUSTDOCFLAGS=-D warnings cargo doc` (9 crates) | pass |
| `cargo test --workspace --doc` | 30 passed, 0 failed |
| wasm: `cargo check -p camel-api -p camel-processor -p camel-core -p camel-dsl -p camel-auth -p camel-component-api -p camel-cf-spike --target wasm32-unknown-unknown`; `-p camel-api --target wasm32-wasip2` | pass |
| per commit: `cargo check --all-targets` on the touched crates + `camel-cli` regular+exec, each of commits 12-17, run twice (before and after the second review round) | pass (commit 15 needed the `camel-builder` arm moved into it) |

Test counts, whole crate (lib, integration tests, bins), passed / failed. Not comparable with the Phase II report, which counted differently (for example the DSL figure here includes its integration tests):

| Crate | Passed / failed |
|---|---|
| camel-api | 850 / 0 |
| camel-core | 1349 / 0 |
| camel-dsl | 1396 / 0 |
| camel-processor | 1021 / 0 |
| camel-builder | 201 / 0 |
| camel-auth | 228 / 0 |
| camel-component-api | 181 / 0 |
| camel-config | 557 / 0 |
| camel-bundles | 32 / 0 (58 / 0 with `--features security`) |
| camel-component-http | 697 / 0 |
| camel-integration-test | 317 / 0 |
| camel-cf-spike | 31 / 0 (7 unit, 24 gateway) |
| camel-component-llm `--features decisions` (lane) | 388 / 0 |
| camel-test `dev_watch_*` (lane), `integration-tests --no-run` (lane) | pass |
| camel-cli regular+exec (lane) | 1130 / 0 |

Regressions found while doing this, all fixed: three crates (`camel-bundles`, `camel-integration-test`, `camel-cli`) matched `BuilderStep` exhaustively and stopped compiling, and so did `camel-builder` in one intermediate commit; the missing-docs ratchet; a clippy `manual_is_multiple_of` in the clock; two rustdoc links; ~25 DSL tests asserted `BuilderStep::Processor` for lowerings that are now `Classified`.

**Flaky test seen once, not caused by this change as far as measured:** `camel-cli` `compiled_artifact_test::route_server_drains_inflight_request` failed once in an earlier full parallel run (96 tests, 244 s), passed 3/3 alone, and passed in the final full run. It is a drain-budget timing test; this change does not touch the HTTP consumer or the drain path. Not re-run against `main`, so this is an inference.

Workerd (local, `wrangler dev`, rebuilt from the final tree; `evidence/phase3/`): `e2e` 20/20 (0 upstream-deadline 504s in the 300-parallel batch), `eips` 4/4, `clock` 3/3.

## 13. Remaining gaps

- **Beans, custom languages and strategies have no classification in the Worker deployment**: the profile supports `classify_extension`, but the Worker registers none, so routes using them are rejected. That is the intended default, not a feature.
- Global error handler: the controller passes `Requirements::Unknown`; a restricted host with a global handler that has policies rejects every route. Needs a way for the host to declare it (small change; not done).
- `process_classified` and `ClassifiedProcessor::pure` are **claims**, as trustworthy as the code that makes them. Nothing verifies that a "pure" processor does not sleep. A lint or a test harness that runs a classified processor under a deny-everything clock would close that; not done.
- The adapter's `CallerGone` cleanup, the body-read cancellation and `RequestScope` removal are only exercised end to end through workerd probes that do not observe listener removal directly (workerd exposes no listener count). Read from the code, not measured.
- Zero-duration and `timeout`-vs-zero-deadline clock parity are not probed in workerd (section 6).
- Under 300 concurrent requests with a 1 s upstream deadline, the batch is marginal on a loaded host (load average 10-16 during this run): 504s from the deadline appeared in some runs and no cross-talk in any. The probe now counts them separately. Phase II's batch wall time was 0.67 s on a quieter machine; the same probe gave 1.3-1.6 s here while the sequential path was no slower (`perf.mjs` p50 19.8 ms vs 23.3 ms), so this is read as host load, **not proven**.
- `split` and `recipient_list` panic containment is a native behaviour change (section 5); it deserves its own review.
- **`wasm32-wasip*` is still treated like `wasm32-unknown-unknown` outside `camel-api`.** `camel-core` drops `tokio/fs` and `DiskPayloadStore` on any `wasm32` (its comment only justifies `wasm32-unknown-unknown`), and `camel-auth` selects the `rust_crypto` backend and a `getrandom 0.2` `js` feature on any `wasm32` (the `js` feature does nothing on WASI). Both predate this patch set (Phase II commits); the clock, the only thing Phase III changed, is gated on `target_os = "unknown"`. Not fixed, and not tried on wasip2 beyond `cargo check -p camel-api`.
- Security: `ref`, `wasm` and `permission` policies resolved through host registries are always Unknown; only the built-in `roles`/`scopes` policies plus a host-declared authenticator classify. The host's one declaration covers every authenticator in its `SecurityCompileContext`.
- Branch-mode scoping has tests for the route pipeline and the aggregate-split post pipeline; the aggregate-split pre pipeline and the resequencer continuation share the wrapper but are not tested individually (section 5).
- Not done, per scope: arbitrary URL egress, extra storage providers, a generic Platform trait, a permanent Worker flavor.

## 14. Proposed ADR text (not committed)

> **Execution requirements are declared at construction.** A processor, or the code that builds one, states what it needs from the host as `Requirements` (`Unknown` by default, `Declared(set)` when classified). Vocabulary lives in `camel-api`; the walk and host profiles live in `camel-core`. Restricted host profiles are allowlists and reject `Unknown`; the native profile accepts everything. Per-instance, shared and durable state are separate capabilities. A rejection is `CamelError::Capability` and stays typed through registration and compilation. Branch execution mode is a host decision, not a property of the ambient runtime.
