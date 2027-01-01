# Design: wasm-gate-and-deadline

## Approach

### Probe P-23 — dropping a pending `run_concurrent` is cancellation-safe

wasmtime 51's `StoreContextMut::run_concurrent` documents (and implements) a
drop path: its internal `Dropper` clears the store's `event_loop_running` flag
and drops the closure's future. Its docs explicitly recommend applying
timeouts to the entire `run_concurrent` call rather than inside it — the shape
used here. The streaming-input watchdog already drops the same future in
production.

**Probe result (executed 2027-01-01):** `cargo test -p camel-component-wasm
--lib dropping_pending_run_concurrent_is_cancellation_safe` passes — a real
wasmtime `Store` whose `run_concurrent` closure awaits a never-resolving host
future is polled once, dropped, and the store dropped with no panic; a fresh
store on the same engine then completes a second `run_concurrent` normally.

### 1. Single-sourced wrapper grammar (`camel-component-api`)

Move `unwrap_delegate_uri`, `effective_consumer_uri`, `WRAPPER_SCHEMES` and
`MAX_WRAPPER_DEPTH` verbatim from
`camel-core/src/lifecycle/adapters/route_security.rs` into
`camel_component_api::wrapper_uri` (pure `&str`, no deps; compiles in the
wasm32 `--no-default-features` kernel check). Add `is_wrapper_scheme(&str)`.
`route_security.rs` re-exports the moved names: `pub(crate) use
camel_component_api::wrapper_uri::{MAX_WRAPPER_DEPTH, effective_consumer_uri,
unwrap_delegate_uri};` (existing tests reach them via `use super::*`;
`route_controller_trait.rs` import path unchanged). Route rejection-message
constants stay in `camel-core`. `camel-master`'s `MasterUriConfig::parse` is
untouched; the helper doc records it mirrors it. No component references
`camel_core::` (`lint-component-deps`); no second copy of the grammar.

### 2. Wrapper-aware call gate (`camel-component-wasm`)

`pub(crate) fn check_call_capability(caps: &WasmCapabilities, uri: &str) ->
Result<(), bindings::camel::plugin::types::WasmError>` in `capabilities.rs`,
used by BOTH `camel_call_impl` and `camel_poll_impl` (and the test helper
`camel_call_gate`) **before** any registry lookup or endpoint creation:

1. Extract the outer scheme (`uri.split(':').next()`); empty → invalid URI.
2. If the outer scheme is a wrapper: `unwrap_delegate_uri` must succeed (else
   malformed wrapper). The delegate must contain `:` and its scheme must be
   non-empty with only ASCII alphanumeric or `-` characters — the `parse_uri`
   grammar `MasterComponent::create_endpoint` uses (`camel-endpoint/src/uri.rs`).
   A delegate whose scheme is itself a wrapper is denied (nested when it
   unwraps, malformed inner otherwise).
3. Every layer scheme (outer + delegate) must satisfy `caps.can_call(scheme)`.

Named helper tests (`capabilities.rs`): `outer_only_denies_wrapped_file`
(allow=`master`, `master:l:file:/x` → Err naming `file`),
`both_granted_allows_wrapped_file` (allow=`master,file` → Ok),
`nested_wrapper_chain_denied` (`master:a:master:b:log:x`),
`malformed_wrapper_denied` (`master:lock`, `master::file:/x`, `master:l:`,
`master:l:noscheme`, `master:l:bad_scheme:/x`).

Wiring tests (`host_functions.rs`, using a real `run_concurrent` `&Accessor`
over a recording `ComponentContext` whose `resolve_component` counts calls):
`camel_call_denies_wrapper_before_registry_lookup` and
`camel_poll_denies_wrapper_before_registry_lookup` invoke the actual
`camel_call_impl` / `camel_poll_impl` entry point with only `master` granted
and `master:l:file:/x`; each asserts the error names `file` AND the registry
recorded zero lookups (the pure-helper tests cannot catch an entry point that
skips the gate).

### 3. Invocation wall-clock deadline (`camel-component-wasm`)

**One clock.** `deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs)`
is computed once per invocation BEFORE `create_host_state`/instantiation and
carried through guest execution until completion or the return-stream handoff.
The same instant drives BOTH enforcement and the poll clamp, and on every
deadline-bounded path `with_invoke_deadline_at(deadline, …)` wraps
`instantiate_async` as well as the guest call (an await left outside the timer
would not be bounded: processor instantiation currently precedes
`spawn_return_drain`; bean `new_bean` shares one store across instantiation,
`init` and `call_methods`). `process_streaming_exchange` and `WasmBean::call`
extract the input body shape first so the deadline/host-state choice is made
before store creation.

New `deadline.rs`:
- `invocation_deadline(timeout_secs: u64) -> tokio::time::Instant` =
  `Instant::now() + Duration::from_secs(timeout_secs)`.
- `clamp_poll_timeout_ms(requested_ms: u32, remaining: Option<Duration>) -> u32`
  — `None` → unchanged; `Some(r)` → `min(requested, r.as_millis()` saturated to
  `u32)`; elapsed/zero → `0`. `run_async_poll` takes the invocation deadline
  as a parameter and computes the clamp from `deadline.saturating_duration_since(now)`
  AFTER poller creation, immediately before `PollingConsumer::receive`, so the
  remaining budget is measured at `receive` (not before registry/endpoint work).
- `with_invoke_deadline_at(deadline, timeout_error, fut)` — generic over the
  caller's error type `E`. NOT `tokio::time::timeout_at` (it polls the inner
  future first) and not a biased `select!` alone (a ready timer is not clock
  expiry — tokio rounds timer deadlines up to a millisecond tick, so `Sleep`
  can still be pending after the deadline). Implemented as a `poll_fn` over
  the pinned `fut` and a pinned `sleep_until(deadline)` used only for
  wakeups: on EVERY poll it first checks `Instant::now() >= deadline` → `Err`
  (rejecting an expired budget before polling `fut`), then polls `fut`, then
  registers the timer waker (a timer ready before `deadline` is re-armed with
  `reset(deadline)` and the task self-wakes, because a fired `Sleep` holds no
  waker); on expiry `fut` (and the store it owns) is
  dropped. The wasm paths pass `WasmError::Timeout { plugin, timeout_secs }`;
  the policy paths pass the equivalent `CamelError`/`AuthError` whose message
  embeds the `WasmError::Timeout` payload (their signatures cannot carry
  `WasmError`). Applied around `instantiate_async` and around direct one-shot
  `run_concurrent` calls (`call_process`, `call_init_once`, plugin-context
  `init`/`call_methods`, policy `evaluate`). For the processor and bean paths
  that use `spawn_return_drain`, it is NOT wrapped around the drain-owning
  `run_concurrent`: those enforce the same instant only through the phase-one
  `InvokeBound::Deadline`, so a stream handed off before the deadline keeps
  draining past it (bounded by `no_progress_timeout`).

**Deadline-bounded paths** (absolute deadline from invocation start): non-stream
processor invoke and bean invoke (via `spawn_return_drain`), bean method
discovery (`WasmPluginContext::new_bean`'s `call_methods`, same shared
deadline as instantiation + `init`), `call_process`, `call_init_once`,
plugin-context `init` (`new`/`new_bean`), and security/permission policy
`evaluate`. `WasmHostState` gains a public
`invocation_deadline: Option<tokio::time::Instant>` field (a semver break for
external struct literals; none exist in the workspace — documented in
proposal). `WasmPluginContext::create_store`'s public signature is preserved;
a crate-private `create_store_with_deadline(properties, deadline)` is added and
`create_store` delegates to it with `None`.

**Streaming-input path** keeps the progress-reset stall window
(`InvokeBound::Stall(Duration)`, unchanged contract and error text): there is
no store-creation-anchored absolute deadline, so the host-state deadline stays
unset and a suspended poll's bound is the LIVE stall window — the watchdog
fires `timeout_secs` after the last shipped chunk and drops the invoke future
(cancelling the poll), resetting on progress. The post-handoff return drain
keeps `no_progress_timeout`. The long-lived source `run` is not deadline-bound
(own cancel/epoch stop tripwire).

**Scaffold change.** `spawn_return_drain` takes `InvokeBound` instead of
`Option<Duration>`: `#[cfg(test)] Unbounded` (test-only, with a `#[cfg(test)]`
match arm), `Stall(Duration)`, or `Deadline { deadline: Instant, error: WasmError }`.
`drive_with_drain_watchdog` phase 1 for `Deadline` uses the same `poll_fn`
clock discipline (pinned `run_fut`, pinned `drain_started.notified()`, pinned
`sleep_until(deadline)` for wakeups): on EVERY poll it (1) polls the handoff
notify first (a committed handoff wins even at expiry), (2) checks
`Instant::now() >= deadline` → `Err` (expiry wins over further guest polling —
the drive is never re-polled after the deadline), (3) polls `run_fut`, then
(4) polls the timer only to register its waker: when the timer reports ready,
it re-arms an early timer, self-wakes and returns `Pending`, so the next poll
checks the committed handoff first and otherwise returns `Timeout` (a fired
`Sleep` holds no waker; `Pending` without the self-wake strands the
invocation). `with_invoke_deadline_at` applies the same per-poll clock check.
The timer is a parameter of the private helpers `with_invoke_deadline_timer`
and `deadline_phase_one`, so tests inject an early-firing timer. `Stall` keeps
its existing loop.

**Cleanup and single publication point.** The production `make_drive` closures
(`runtime.rs`, `bean.rs`) no longer send errors through the handoff sender
themselves. `spawn_return_drain` is the only error publisher: after the drive
select yields (watchdog timeout, cancellation, or an inner error such as an
epoch-interruption `WasmError::Timeout`), it drops the store and the held
`OwnedSemaphorePermit` first, and only then forwards `Err` through the handoff
sender / drain terminal and fires the completion notify. Success path: the
handoff was already sent inside `make_drive`; store and permit stay held until
the drain task ends (EOF, drain no-progress timeout, or cancel).

**New error messages carry no URI text.** `redact_url_fail_closed` preserves a
malformed scheme verbatim, so redaction is not used for the new errors: they
are fixed strings (missing scheme, malformed wrapper, malformed wrapper
delegate, nested chain), and the allowlist-denial message names only the
offending scheme.

**Named tests.** `clamp_poll_timeout_max_with_25ms_remaining_is_25`,
`clamp_poll_timeout_expired_is_zero`,
`spawn_return_drain_deadline_releases_permit_before_result` (paused time: hold
the only permit, drive future pending with a drop-probe `AtomicBool` guard,
deadline fires, assert `matches!(result, Err(WasmError::Timeout { plugin,
timeout_secs }) if …)`, drop probe fired, `sem.try_acquire_owned()` succeeds),
`spawn_return_drain_inner_error_releases_permit_before_result` (drive resolves
to `Err(WasmError::Timeout { … })` directly, no watchdog trip; same cleanup
assertions),
`spawn_return_drain_handoff_before_deadline_keeps_draining` (handoff before
deadline; advance past deadline but short of `no_progress_timeout`; drain
stays live and permit stays held until completion),
`invoke_deadline_handoff_priority_over_expiry` (drain_started already notified
+ expired deadline → phase 2 runs),
`invoke_deadline_expired_rejects_before_polling` (expired deadline, drive that
sets a polled flag → error returned, drive never polled),
`with_invoke_deadline_returns_timeout_for_pending_future`,
`with_invoke_deadline_expired_rejects_before_polling`,
`with_invoke_deadline_no_second_poll_after_expiry`,
`invoke_deadline_no_second_poll_after_expiry` (pinned futures, poll counted
inside a `poll_fn`; asserts Timeout with exactly one inner poll),
`with_invoke_deadline_early_timer_rearms_and_self_wakes`,
`invoke_deadline_early_timer_rearms_and_self_wakes`,
`invoke_deadline_timer_ready_rechecks_handoff_first` (injected early timer;
counting waker proves the re-arm and self-wake leave no strand),
`dropping_pending_run_concurrent_is_cancellation_safe` (probe P-23).

## Affected crates

- `camel-component-api`: new `wrapper_uri` module (pure move + tests).
- `camel-component-wasm`: `capabilities.rs`, new `deadline.rs`,
  `host_functions.rs`, `runtime.rs`, `return_stream.rs`, `bean.rs`,
  `wasm_plugin_context.rs`, `security_policy.rs`, `authorization_policy.rs`,
  `lib.rs`, new `tests/invocation_deadline.rs`.
- `camel-core`: `route_security.rs` imports the moved grammar (identical
  behavior; no logic change).

## Architecture boundaries

Components depend only on ports (`camel-component-api`); `camel-core` calls
the port helper; no component references `camel_core::`. The gate stays inside
the camel-component-wasm host-function boundary. No WIT/ABI/control-plane/DSL
change. ADR-0050 (wasm capability allowlist) and ADR-0032 (bounded untrusted
input) govern.

## Alternatives considered

- **String-scan every `:` segment for the allowlist**: rejects URIs with `:` in
  the authority/query and does not match the core grammar; rejected.
- **`camel-api` instead of `camel-component-api` for the grammar**: both
  compile for wasm32, but `camel-component-api` is the port both crates already
  depend on; avoids widening `camel-api` with adapter-shaped helpers.
- **Hard deadline for streaming input too**: would change the documented
  progress-reset streaming contract and the existing watchdog tests; the
  alert's gap is non-stream (`None` watchdog). Streaming keeps the live stall
  window and store epoch deadline.
- **Reuse `Stall` for non-stream with `Some(timeout)`**: returns
  `GuestPanic("invoke stalled")`, not `WasmError::Timeout`; the explicit
  `Deadline` bound gives the structured timeout error and leaves the streaming
  watchdog error untouched.
