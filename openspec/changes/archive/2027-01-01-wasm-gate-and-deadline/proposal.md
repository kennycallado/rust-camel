# Proposal: wasm-gate-and-deadline

## Why

Two GitHub AI Scan alerts (2026-12-30, run 52838952950), triaged confirmed by
the e_opus ruling `ruling-eopus-gh-ai-scan-2026-12-30.md` (§T4), break two
ADR-0050 postures in the WASM plugin host. bd `rc-jllq9` (P2).

- **#20 (CWE-863):** `camel_call`/`camel_poll` gate only the outer URI scheme
  (`host_functions.rs:453`, `:493`) and then hand the unrestricted component
  registry to endpoint creation. With `allow_call_schemes = "master"` a guest
  can reach `master:l:file:/x` (or a master-wrapped SQL endpoint) through the
  master delegate, invoking a component it was never granted. The wrapper
  grammar (`master:<lock>:<delegate>`) is duplicated today: `camel-core` owns
  `unwrap_delegate_uri`/`effective_consumer_uri` as `pub(crate)`, and the wasm
  component must not depend on `camel-core` (`lint-component-deps`).
- **#23 (CWE-400):** the invocation watchdog is armed only for `Body::Stream`
  input (`runtime.rs:368`). A non-streaming guest suspended in a host future
  (`camel_poll` with `timeout_ms = u32::MAX` ≈ 49.7 days, or an arbitrary
  `camel_call` producer) holds the producer's concurrency permit for that
  whole time: epoch interruption cannot preempt an awaited host future, and
  `timeout_secs` is documented as honored end to end but is not.

## What Changes

- **Single-sourced wrapper grammar** in `camel-component-api`
  (`wrapper_uri` module): `unwrap_delegate_uri`, `effective_consumer_uri`,
  `WRAPPER_SCHEMES`, `MAX_WRAPPER_DEPTH`. `camel-core/route_security.rs`
  re-imports the moved function (no duplicate copy; `lint-single-source`).
  `camel-master`'s `MasterUriConfig::parse` stays untouched (out of scope).
- **Wrapper-aware call gate** (`check_call_capability(&caps, uri)` in
  `camel-component-wasm`): every layer's scheme must be in the allowlist;
  malformed `master:` wrappers and nested wrapper chains fail closed; used by
  both `camel_call_impl` and `camel_poll_impl`.
- **Invocation wall-clock deadline**: non-stream/`call_process` invocations get
  a hard deadline of `timeout_secs` that drops the pending `run_concurrent`
  future and its store, returns `WasmError::Timeout`, and releases the permit;
  `camel_poll` clamps the guest's `timeout_ms` to the remaining invocation
  deadline.
- **Spec delta** in `wasm-sandbox-hardening` (canonical capability owning the
  WASM host sandbox).

Explicitly excluded: `camel-master`, canonical specs, other alert tickets,
`wasm` source world timeout semantics, and any change to the streaming
progress-reset watchdog contract.

## Acceptance criteria

- allow=`master`: `master:l:file:/x` denied; allow=`master,file`: allowed;
  `master:a:master:b:log:x` denied; malformed wrapper denied, for both
  `camel_call` and `camel_poll`, before any endpoint creation (unit proof of
  `check_call_capability`, no guest needed).
- A non-stream invocation whose run future never resolves returns exactly
  `WasmError::Timeout { plugin, timeout_secs }` at `timeout_secs`; the pending
  run future and store are dropped and the permit is released BEFORE the
  timeout result is published (paused-time test through `spawn_return_drain`).
- `camel_poll` clamp unit tests: `timeout_ms = u32::MAX` with 25 ms remaining
  yields 25; an expired deadline yields 0.
- Existing wasm lib tests and streaming watchdog tests stay green.
- `cargo xtask lint-single-source`, `cargo xtask lint-component-deps`,
  `openspec validate --strict`, and `scripts/gates-local.sh` exit 0.

## Risk budget

Low. Two additive gates on the host-function entry points; no ABI/WIT change,
no wire-format change. `WasmPluginContext::create_store`'s public signature is
preserved; `WasmHostState` gains one public `invocation_deadline` field, which
is a source-breaking change for external struct literals (none exist in the
workspace; disclosed in design). `camel-core` behavior is unchanged because
core imports the identical grammar it already ran. Timeout changes affect
only invocations that previously could hang indefinitely; normal streaming
invocations that make progress within `timeout_secs` are unchanged.
