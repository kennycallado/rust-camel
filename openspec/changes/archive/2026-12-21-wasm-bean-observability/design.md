# Design: wasm-bean-observability

## Probe / audit findings (bd rc-igvrl)

- Dead path confirmed at both bean-world store sites in
  `crates/components/camel-component-wasm/src/wasm_plugin_context.rs`:
  the init store in `new_bean` (~:195-210) and every per-call store in
  `create_store` (~:261-282) pass `Arc::new(NoOpComponentContext)` as the
  `RuntimeObservability` argument of `WasmRuntime::create_host_state`
  (`runtime.rs:137`, second parameter, threaded by rc-zakf).
- What a bean guest's `camel_call` actually uses
  (`host_functions.rs:91-130`, host functions read
  `store.observability` at :468/:510): `run_async_call` resolves the URI's
  scheme via the registry, calls `create_endpoint(&uri, &*registry)`, then
  `endpoint.create_producer(observability, ..)` — the dynamic producer's
  component-metrics facade, error increments, and counters all flow through
  the handle stored in the host state.
- NoOp still legitimately reachable in the authorization-policy and
  security-policy worlds: both are built by `WasmPluginContext::new` with
  `WasmCapabilities::denied()` (`capabilities::denied()` at :117), so
  `camel_call` is capability-rejected before the handle is read. Those
  worlds keep NoOp; only the bean world derives a real handle.

## Approach

Seam (b): derive the handle from the registry via a small adapter.

- The `RuntimeObservability` blanket impl covers sized `T: ComponentContext`
  only (`camel-component-api/src/runtime_observability.rs`), so
  `Arc<dyn ComponentContext>` does not coerce to `Arc<dyn RuntimeObservability>`.
  `wasm_plugin_context.rs` gains a private `RegistryObservability` adapter
  wrapping `Arc<dyn ComponentContext>` and delegating `metrics`, `health`,
  `component_metrics` (levers via `component_metric_levers()`), and
  `in_flight_counter` to the registry — mirroring the blanket impl.
- `WasmPluginContext` gains `observability: Arc<dyn RuntimeObservability>`,
  supplied through `build()`:
  - `new_bean` passes `Arc::new(RegistryObservability { registry: registry.clone() })`;
    the init store consumes `ctx.observability.clone()`.
  - `create_store` uses `self.observability.clone()` instead of a fresh NoOp.
  - `new` (authorization-policy/security-policy worlds) passes
    `Arc::new(NoOpComponentContext)` with the unreachable-path comment.
- `WasmBean::new` and `new_bean` signatures stay unchanged; the production
  caller (`camel-bundles/src/bean_boot.rs:227`) already constructs a
  `RegistryComponentContext` carrying `ctx.metrics()` and component metric
  levers, so the derived handle is the real production collector. Option (a)
  (explicit parameter) was rejected: same behavior, more churn
  (bean_boot + five test callers).
- Behavior parity: a NoOp registry still yields NoOp metrics through the
  adapter, so guests that never call `camel_call` observe no delta;
  `camel_poll` reads the handle but does not use it
  (`host_functions.rs:165-170`).
- Compatibility note (explicitly accepted): `WasmPluginContext` is publicly
  exported (`lib.rs:47`) and all current fields are public, so adding a
  field breaks external struct literals and exhaustive destructuring of the
  struct. No struct-literal construction or exhaustive destructure of
  `WasmPluginContext` exists in the workspace (verified during blessing);
  the break is accepted for out-of-tree consumers in exchange for keeping
  the factory signatures stable.

## Fixture and tests

- New fixture crate
  `tests/fixtures/camel-call-bean-guest` (standalone `[workspace]` crate,
  `wit_bindgen::generate!({ world: "bean", path: "../../../wit" })`,
  following `domain-error-guest`): `init(config)` calls
  `bindings::camel::plugin::host::camel_call` once when the config carries
  an `init-uri` pair (proving the `new_bean` init-store handle; a failure
  there propagates as `Err`). Bridge note for the init leg: wit-bindgen
  0.58 follows the WIT annotations, so it generates `camel_call` as an
  `async fn` binding — there is no sync shim. `invoke` is async-lifted and
  simply `.await`s the binding. `init` is a SYNC-lifted export, so the
  fixture wraps the async import in an explicit
  `wit_bindgen::rt::async_support::block_on(..)` (wit-bindgen 0.58's
  `rt::async_support::block_on`). Wasmtime's immediate-return rationale
  holds when the entire host call completes on its first poll: the fake
  `fake:ok` producer's future returns `Ok` immediately (no timers, no I/O),
  so the block_on observes a completed task and never suspends the sync
  export.
  `methods` reports `call`; `invoke` treats the exchange input body text as
  the target URI and calls
  `bindings::camel::plugin::host::camel_call(uri, payload)`, writing the
   reply in place in `input.body` (bean convention — `bean.rs:297-299`;
   NOT the plugin-path output body) or propagating the yielded `wasm-error`. Built
  with `cargo build --target wasm32-wasip2`; the prebuilt `.wasm` and the
  crate source are committed.
- Integration test (new `tests/bean_camel_call_observability.rs`, run like
  `bean_streaming_integration.rs`, not ignored). The `ComponentContext`
  double records emissions in a `MetricsCollector`, enables the component
  lever for the `fake` scheme, and resolves `fake` to a fake component
  whose producer emits through whatever handle it receives
  (`component_metrics("fake").observe("call", failed)` — the second
  parameter is `failed`: success emits only `("fake", "call", "success")`
  with no error increment, failure emits `("fake", "call", "failure")`
  plus the `("fake", "e:fake:call")` error family in one call). `WasmConfig`
  sets `allow_call_schemes: "fake"` (the default denies every scheme — the
  tests must actually grant the capability):
  1. `bean_camel_call_success_emits_component_operation` — body `fake:ok`;
     asserts the reply text in the exchange INPUT body
     (`exchange.input.body == Body::Text("fake-call-reply")` — the bean
     convention transforms input.body in place, and
     `serde_bridge::wasm_to_exchange` maps guest `input.body` to host
     `input.body`; the fixture leaves `output` unset), exactly one
     `("fake", "call", "success")` record, and no error increment.
  2. `bean_camel_call_producer_failure_emits_error_family` — body
     `fake:fail`; the fake producer returns a recognizable error, the
     fixture propagates the yielded `wasm-error`, `WasmBean::call`
     surfaces it, and the collector shows exactly one
     `("fake", "call", "failure")` record and one
     `("fake", "e:fake:call")` increment. The failure is producer-internal:
     a lookup or capability error never reaches the producer, so both
     would prove nothing about the handle.
  3. `bean_init_path_camel_call_reaches_init_store_handle` — passes
     `init-uri: fake:ok` in the bean config map so `init()` performs the
     call through the separate init store built in `new_bean`; asserts the
     recorded success operation. If only that store were reverted to NoOp,
     this test fails while tests 1-2 stay green.
  Before the fix all three drop their emissions on the floor via NoOp.
- Existing `WasmBean::new` callers (`bean.rs` unit tests,
  `bean_streaming_integration.rs`, `return_stream_integration.rs`) compile
  unchanged — signatures do not move.

## Affected crates

- `camel-component-wasm`: adapter + field + store wiring, new fixture crate
  and test under `tests/`.
- `camel-bundles`: none (caller seam unchanged under seam (b)); listed only
  to confirm no edit is needed.

## Architecture boundaries

Components layer only (`camel-component-wasm` internals). The
`RuntimeObservability` port (ADR-0012) is consumed, not modified;
`camel-component-api` is untouched. No Runtime/DSL/Services/Languages/
Functions surface changes.

## Spec disposition

`skip_specs: true` — canon pins no bean-world `camel_call` observability
rule. `openspec/specs/component-metrics-emission/spec.md` proves the
producer-driven wasm invoke path (rc-zakf landing);
`openspec/specs/wasm-sandbox-hardening/spec.md` pins capability gating, not
handle wiring. This change repairs a dead delegation of the existing
ADR-0012 port; no normative requirement is added or altered.

## Phases

Omitted — single-phase change.
