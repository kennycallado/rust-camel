# wasm-sandbox-hardening Specification

## Purpose
Hardening of the WASM host sandbox. The host state store enforces bounded
allocations, the linker registers only clock and random WASI interfaces, no
world inherits host stderr, and the listener bind stays
operator-authoritative.
## Requirements
### Requirement: Host-side key-value store MUST enforce bounded allocations

The WASM host-side `StateStore` and `WasmHostState::properties` MUST enforce
configurable limits on key count, key byte length, and value byte length. These
limits are independent of Wasmtime `StoreLimits`, which covers guest linear
memory, instances, and tables but not host-side HashMap allocations.

#### Scenario: StateStore rejects oversized key

- **WHEN** a guest calls `host_store` with a key exceeding the configured
  `max_key_bytes` limit
- **THEN** `StateStore::store` returns `Err` with a message naming the limit
- **AND** the key-value pair is not inserted into the HashMap

#### Scenario: StateStore rejects oversized value

- **WHEN** a guest calls `host_store` with a value exceeding the configured
  `max_value_bytes` limit
- **THEN** `StateStore::store` returns `Err` with a message naming the limit
- **AND** the key-value pair is not inserted into the HashMap

#### Scenario: StateStore rejects entry count overflow

- **WHEN** a guest calls `host_store` with a new key (not already present) and
  the HashMap already contains `max_kv_entries` entries
- **THEN** `StateStore::store` returns `Err` with a message naming the limit
- **AND** the key-value pair is not inserted

#### Scenario: StateStore allows update within bounds

- **WHEN** a guest calls `host_store` with an existing key (already present)
  and a value within the `max_value_bytes` limit
- **THEN** the value is updated in place
- **AND** the entry count does not increase

#### Scenario: set_property_impl rejects oversized key or value

- **WHEN** a guest calls `set_property` with a key exceeding `max_key_bytes`
  or a value exceeding `max_value_bytes`
- **THEN** `set_property_impl` does not insert the pair
- **AND** returns early without modifying `self.properties`

### Requirement: WASM linker MUST register only clocks and random WASI interfaces

The WASM linker MUST NOT register the full WASI p2 interface surface. Only
`wasi:clocks` and `wasi:random` MAY be registered. Filesystem, sockets, CLI,
environment, and stdio interfaces MUST be absent from the linker. A guest that
imports a disallowed WASI interface MUST fail at instantiation, not at runtime.

#### Scenario: Selective WASI registration for processor/bean/policy worlds

- **WHEN** `WasmRuntime::new` or `WasmPluginContext::new` constructs a linker
- **THEN** the linker contains only `wasi:clocks` and `wasi:random` interface
  registrations
- **AND** no call to `wasmtime_wasi::p2::add_to_linker_async` exists

#### Scenario: Selective WASI registration for source world

- **WHEN** `source_host::add_to_linker` constructs a linker
- **THEN** the linker contains only `wasi:clocks` and `wasi:random` interface
  registrations
- **AND** no call to `wasmtime_wasi::p2::add_to_linker_async` exists

### Requirement: WASM host MUST NOT inherit host stderr in any world

No WASM world (processor, bean, policy, or source) MUST inherit the host's
stderr via `WasiCtxBuilder::inherit_stderr()`. Guests use `camel_call` for
logging output.

#### Scenario: No inherit_stderr in create_host_state

- **WHEN** `WasmRuntime::create_host_state` constructs a `WasiCtx`
- **THEN** the `WasiCtxBuilder` chain does not call `.inherit_stderr()`
- **AND** all four worlds have identical (no-stdio) WASI contexts

#### Scenario: No inherit_stderr in source world

- **WHEN** `SourceConsumer` constructs a `WasiCtx` for the source world
- **THEN** the `WasiCtxBuilder` chain does not call `.inherit_stderr()`
- **AND** the source world WASI context matches the other three worlds

### Requirement: WASM source listener bind governance

The host SHALL treat the listener bind as operator-authoritative.
When the operator declares a `bind` URI query parameter and the guest
declares a matching `listener_spec.bind` (equal after normalization),
the host SHALL bind exactly that address. When the two differ, the
consumer SHALL fail during startup — after the guest reveals its
listener spec and before `TcpListener::bind` — with an error naming
both addresses; the guest-declared bind SHALL NOT be silently
overridden. When the operator declares no bind, the guest-declared
bind SHALL be used but SHALL pass through the same per-bind exposure
gate as any other transport bind before the TCP listener is created.
A `bind` forwarded from the route URI through guest config SHALL NOT
bypass the gate.

#### Scenario: matching binds produce one listener

- **GIVEN** a `wasm:` source route with `?bind=127.0.0.1:8080` and a
  guest declaring `listener_spec.bind = "127.0.0.1:8080"`
- **WHEN** the source consumer starts
- **THEN** the host binds `127.0.0.1:8080` and exactly one listener
  exists

#### Scenario: conflicting binds fail before the socket is bound

- **GIVEN** a `wasm:` source route with an operator-declared bind and
  a guest-declared `listener_spec.bind` that differs after
  normalization
- **WHEN** the source consumer starts
- **THEN** startup fails with an error naming the route, the operator
  bind, and the guest bind, and no TCP listener is bound

#### Scenario: guest-declared non-loopback bind is gated

- **GIVEN** a `wasm:` source route with no operator bind whose guest
  declares `listener_spec.bind = "0.0.0.0:8080"` and a `Public` plan
- **WHEN** the source consumer starts
- **THEN** startup fails unless the operator acknowledged that bind
  with `allow_public_exposure = true`

### Requirement: WASM host call gate MUST cover every wrapper layer

`camel_call` and `camel_poll` MUST authorize a guest-supplied URI by checking
EVERY layer's scheme against the guest's capability allowlist, not only the
outermost scheme. A delegating wrapper URI (`master:<lock>:<delegate>`) MUST be
unwrapped with the single wrapper-grammar helper shared with `camel-core`
(`camel-component-api::wrapper_uri`): the outer wrapper scheme AND the delegate
scheme MUST both be in the allowlist. Before authorization, the delegate MUST
carry a `:` separator and a valid scheme (non-empty, ASCII alphanumeric or
`-`), matching the `parse_uri` grammar `MasterComponent` uses to resolve the
delegate. A malformed `master:` wrapper, a delegate without a valid scheme, and
a nested wrapper chain (`master:a:master:b:...`) MUST be denied (fail-closed)
regardless of allowlist contents, and denial MUST happen before endpoint or
producer creation.

#### Scenario: wrapper delegate outside the allowlist is denied

- **GIVEN** a guest whose allowlist is `master`
- **WHEN** the guest calls `camel_call` OR `camel_poll` with
  `master:l:file:/x`
- **THEN** the call is denied naming the `file` scheme
- **AND** no endpoint or producer is created (the registry is never consulted)

#### Scenario: wrapper and delegate both allowlisted are allowed

- **GIVEN** a guest whose allowlist is `master,file`
- **WHEN** the guest calls `camel_call` OR `camel_poll` with
  `master:l:file:/x`
- **THEN** the capability gate passes and the call proceeds to endpoint
  creation

#### Scenario: nested wrapper chain is denied

- **GIVEN** a guest whose allowlist is `master,log`
- **WHEN** the guest calls `camel_call` OR `camel_poll` with
  `master:a:master:b:log:x`
- **THEN** the call is denied as a nested wrapper chain

#### Scenario: malformed wrapper is denied

- **GIVEN** a guest whose allowlist is `master`
- **WHEN** the guest calls `camel_call` OR `camel_poll` with `master:lock`
  (no delegate), `master::file:/x` (empty lock), `master:l:` (empty delegate),
  `master:l:noscheme` (delegate without a `:` separator), or
  `master:l:bad_scheme:/x` (invalid scheme character)
- **THEN** every call is denied as a malformed wrapper URI

### Requirement: WASM guest invocation MUST be bounded by timeout_secs on every path

Every non-streaming guest invocation SHALL be bounded by an absolute
wall-clock deadline of `timeout_secs` computed once at invocation start
(before store creation and instantiation) and carried unchanged through guest
execution to completion or to the return-stream handoff. This covers the
non-stream processor and bean invokes, bean method discovery (`call_methods`),
`call_process`, `call_init_once`, plugin-context `init`, and security/permission
policy evaluation. On expiry the pending `run_concurrent` future and its store
SHALL be dropped, the invocation SHALL fail with `WasmError::Timeout { plugin,
timeout_secs }`, and the producer concurrency permit SHALL be released BEFORE
the timeout result is published to the caller (or to a drain receiver).

The streaming-input processor and bean invokes keep the documented
progress-reset stall window (`timeout_secs` of no progress, reset on each
shipped input chunk) rather than a store-creation-anchored absolute deadline;
a suspended host poll on that path is bounded by the LIVE stall window enforced
by the watchdog (which drops the invoke future when the window expires). The
post-handoff return-stream drain keeps its `no_progress_timeout`, and the
long-lived WASM source `run` (own cancel/epoch stop tripwire) is excluded from
the absolute deadline.

On every deadline-bounded invocation, `camel_poll`'s guest `timeout_ms` SHALL
be clamped immediately before `PollingConsumer::receive` to the remaining time
until that same invocation deadline: `min(requested_ms, remaining_ms)`, with an
elapsed deadline yielding `0`.

On the security/permission policy evaluation paths, whose public signatures
carry `CamelError` / `AuthError` rather than `WasmError`, the deadline SHALL
surface in that error type with the `WasmError::Timeout { plugin,
timeout_secs }` payload embedded in the message (naming the plugin and the
timeout value).

#### Scenario: non-stream invocation suspended in a host future times out

- **GIVEN** a producer with `timeout_secs = N` and a non-streaming exchange
- **WHEN** the guest awaits a host future that never resolves
- **THEN** the invocation returns `WasmError::Timeout` with exactly
  `plugin = <module path>` and `timeout_secs = N` after `N` seconds
- **AND** the run future and its store are dropped
- **AND** the concurrency permit is released before the error is returned

#### Scenario: camel_poll timeout clamps to the remaining deadline

- **GIVEN** a deadline-bounded invocation whose remaining deadline is 25 ms
- **WHEN** the guest calls `camel_poll` with `timeout_ms = u32::MAX`
- **THEN** the host passes exactly `25` ms to the polling consumer's `receive`

#### Scenario: expired deadline clamps to zero

- **GIVEN** a deadline-bounded invocation whose deadline has already elapsed
- **WHEN** the guest calls `camel_poll` with any `timeout_ms`
- **THEN** the host passes `0` to the polling consumer's `receive`

