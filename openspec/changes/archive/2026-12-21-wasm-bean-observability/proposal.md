# Proposal: wasm-bean-observability

## Why

Bean-world WASM guests can call `camel-call` through the shared
`camel:plugin/host` import when `allow_call_schemes` is non-empty, but the
host state they run against carries a NoOp observability handle. Both store
construction sites in the bean world — the init store in
`WasmPluginContext::new_bean` and every per-call store built by
`WasmPluginContext::create_store` — pass
`Arc::new(NoOpComponentContext)` as the `RuntimeObservability` argument to
`WasmRuntime::create_host_state`. A bean guest's `camel_call` therefore
resolves its dynamic producer with a handle whose `metrics()` drops every
emission: component operations, error increments, and exchange counters from
guest-initiated calls are silently lost. This is the bean-world residual of
bd rc-zakf (which fixed the same dead path for producer-driven invokes) and
is tracked as bd **rc-igvrl**.

The authorization-policy and security-policy worlds keep the NoOp handle
legitimately: they build capabilities with `WasmCapabilities::denied()`, so
`camel_call` is capability-rejected before the handle is ever read.

## What Changes

- `WasmPluginContext` gains an `observability: Arc<dyn RuntimeObservability>`
  field, supplied at construction and consumed by `create_store`.
- The bean factory derives the real handle from the registry the caller
  already passes: a small adapter wraps `Arc<dyn ComponentContext>` and
  implements `RuntimeObservability` by delegation (the blanket impl is
  sized-only, so `Arc<dyn ComponentContext>` does not coerce directly).
  `WasmBean::new`, `WasmPluginContext::new_bean`, and the production caller
  `camel-bundles` `bean_boot.rs` keep their signatures unchanged.
- The authorization-policy/security-policy world (`WasmPluginContext::new`)
  keeps the NoOp handle with the unreachable-path rationale documented.
- New prebuilt bean-world guest fixture that calls
  `camel:plugin/host.camel-call`, plus an integration test with a recording
  `ComponentContext` double proving the emission reaches the real handle.
- Excluded: no behavior change outside the bean world's observability
  handle; no `docs/**`; no signature churn on the bean factory.

## Acceptance criteria

- `Arc<dyn RuntimeObservability>` is threaded through the bean factory into
  `WasmPluginContext`/`create_store` (bd rc-igvrl AC 1).
- A test with a recording observability double proves a bean-path
  `camel_call` emission reaches the real handle, covering success and
  failure emissions; the NoOp path is no longer reachable there (AC 2).
- Existing bean/producer/policy tests stay green; fixture test counts are
  recorded before/after.

## Risk budget

- Low: the adapter is a pure delegation; non-`camel_call` guests observe no
  delta (NoOp registry still yields NoOp metrics through the adapter).
- Acceptable: committing a prebuilt `.wasm` fixture (established pattern:
  `domain-error-guest.wasm`).
- Out of bounds: touching crates other than `camel-component-wasm` (plus the
  fixture crate under its `tests/fixtures/`), ADRs, `docs/**`, CI.
