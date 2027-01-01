# Spec delta: wasm-sandbox-hardening

## ADDED Requirements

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
