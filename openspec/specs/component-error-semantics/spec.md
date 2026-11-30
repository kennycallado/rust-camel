# component-error-semantics Specification

## Purpose
Error-counter semantics for components. Exhausted retry sequences increment
`camel_errors_total` once, retry attempts and circuit-breaker rejections get
their own counters, and registry-resolved components report to the collector
they were built with.
## Requirements
### Requirement: One error per exhausted retry sequence

The system SHALL increment `camel_errors_total` exactly once for an
exhausted `NetworkRetryPolicy` retry sequence, and SHALL NOT increment it
per retry attempt.

#### Scenario: exhausted sequence counts once

- **WHEN** a policy-driven operation with `max_attempts = 5` fails all
  attempts
- **THEN** `camel_errors_total` for that operation increases by exactly 1
- **AND** `camel_retry_attempts_total{scheme,operation}` increases by 5

#### Scenario: call-site double counting removed

- **WHEN** a component error path wraps its failure in a retry helper
- **THEN** the component error path does not also call `increment_errors`
  for attempts the helper will retry

### Requirement: Per-attempt retry telemetry

The system SHALL expose a counter `camel_retry_attempts_total` with
labels `scheme` and `operation`, incremented once per retry attempt
(including the first), where `scheme` and `operation` values are closed
sets declared by each component.

#### Scenario: attempts visible separately from errors

- **WHEN** an operation retries twice then succeeds
- **THEN** `camel_retry_attempts_total{scheme,operation}` increases by 3
- **AND** `camel_errors_total` does not increase

### Requirement: Circuit-breaker rejections are not errors

The system SHALL count open-breaker fast-fails
(`CamelError::CircuitOpen`) on
`camel_circuit_breaker_rejections_total{route}` and SHALL NOT count them
on `camel_errors_total`.

#### Scenario: open breaker rejection

- **WHEN** an exchange fails fast because the route's circuit breaker is
  open
- **THEN** `camel_circuit_breaker_rejections_total{route}` increases by 1
- **AND** `camel_errors_total` does not increase

#### Scenario: error classification unchanged for callers

- **WHEN** a breaker is open
- **THEN** callers still receive `CamelError::CircuitOpen` classified
  `"circuit_open"` — only metric routing changes

### Requirement: Composite collector delegates error-semantics methods

`CompositeMetricsCollector` (and the MetricsHandle fan-out) SHALL
delegate `increment_retry_attempt` and
`increment_circuit_breaker_rejection` to every member, preserving the
multi-backend fan-out contract of metrics-collection-wiring.

#### Scenario: both backends observe attempts

- **WHEN** two collectors are registered and a retry attempt occurs
- **THEN** both collectors observe the attempt increment

### Requirement: Registry-resolved components deliver errors to the wired collector

The wasm registry component context SHALL return the collector it was
constructed with from `ComponentContext::metrics()` — the late-bound
handle per ADR-0066 — and SHALL NOT substitute `NoOpMetrics` when a
collector was provided.

#### Scenario: registry context returns the wired collector

- **GIVEN** a `RegistryComponentContext` constructed with a recording
  collector
- **WHEN** `metrics()` is called
- **THEN** the returned collector is the one provided at construction

#### Scenario: error family flows through the facade

- **GIVEN** a `RegistryComponentContext` constructed with a recording
  collector
- **WHEN** a failed operation is reported through the blanket
  `RuntimeObservability::component_metrics()` facade
- **THEN** `increment_errors` reaches the wired collector, not NoOp

#### Scenario: no collector wired keeps NoOp semantics

- **GIVEN** a `RegistryComponentContext` constructed without a
  collector (compile-time security scan path)
- **WHEN** `metrics()` is called
- **THEN** a NoOp collector is returned and nothing panics

### Requirement: A WASM guest domain error MUST cross the boundary as a business error

Guests SHALL be able to raise a domain (application) error through the
additive host function `domain-error(code: string, kind: string,
message: string) -> wasm-error`, declared on the `host` interface for the
plugin, bean and authorization-policy worlds and on the `source-host`
interface for the source world. The host implementation SHALL return a
`processor-error` value carrying a reserved domain payload, and the guest
SHALL return that yielded value unchanged (a stream guest resolves the
submitted stream's terminal future with it). Wrapping or reformatting the
yielded value is not supported and falls back to the ordinary trap mapping.

The claim is guest-authored data, not an authenticated channel: any guest can
put any `code`, `kind` and `message` on the wire.

The three host error mappers (`map_plugin_error`, `map_bean_error`,
`map_source_error`) and the exchange-scoped bean/streaming wrappers SHALL
decode the reserved payload to a crate-level `WasmError::Domain { code, kind,
message }`. `From<WasmError> for CamelError` SHALL map that variant to
`CamelError::Business { code, kind, message, data: None }`, preserving `code`
and `kind` verbatim. The mapping SHALL NOT treat the payload as a trap.

Decoding SHALL reject a payload that is not well-formed or whose `code` or
`kind` is blank, so [`CamelError::Business`]'s non-blank contract holds; the
rejected value SHALL keep the mapping that its path had before this change.

The `types.wasm-error` variant SHALL remain exactly its four existing cases;
no case SHALL be added, because an added case is semver-incompatible with
compiled guests.

#### Scenario: domain error becomes the business variant

- **WHEN** a guest yields the value returned by `host.domain-error` and
  returns it from the plugin `process` call (streaming or not) or the bean
  `invoke` call
- **THEN** the host produces `CamelError::Business`
- **AND** `data` is `None`

#### Scenario: domain error survives a guest stream terminal

- **WHEN** a guest resolves a submitted stream's terminal future with the
  value returned by `source-host.domain-error`
- **THEN** the drain maps the terminal error to `CamelError::Business`

#### Scenario: code and kind survive the boundary

- **GIVEN** a guest domain error with `code = "ORDER_NOT_FOUND"` and
  `kind = "not-found"`
- **WHEN** the host maps it
- **THEN** `CamelError::Business` carries `code = "ORDER_NOT_FOUND"` and
  `kind = "not-found"`

#### Scenario: malformed or blank payload falls back to the trap mapping

- **WHEN** the reserved payload is not valid JSON, is missing a field, or has
  a blank `code` or `kind`
- **THEN** the host does not produce `CamelError::Business`
- **AND** the value keeps its path's previous mapping (`ProcessorError` for
  the bean/streaming paths)

#### Scenario: non-domain guest errors keep their path mapping

- **WHEN** a guest returns `processor-error`, `type-conversion`, `io` or
  `timeout`, or any string that does not carry the reserved payload marker
- **THEN** each path maps it exactly as before (the non-streaming plugin and
  stream-terminal paths keep `TypeConversionFailed`/`Io`/`GuestPanic`; the
  bean and streaming plugin paths keep their historical `GuestPanic`)

#### Scenario: lifecycle calls keep their mapping

- **WHEN** a guest's `init`, `configure` or `run` fails with a domain payload
- **THEN** the failure keeps its existing consumer-lifecycle mapping
  (`ProcessorError`), because those calls carry no exchange

#### Scenario: domain errors are not retried by default

- **WHEN** a domain error propagates out of a WASM step with the declarative
  error handler and no explicit retry policy for it
- **THEN** the handler does not redeliver the exchange
- **AND** the circuit breaker does not count the failure

#### Scenario: business error never answers 2xx

- **WHEN** the propagated business error's status is resolved through
  `business_status`
- **THEN** the resolved status is in `400..=599`
- **AND** it is never a 2xx status

#### Scenario: Debug does not disclose business data

- **WHEN** the domain-error path produces `CamelError::Business`
- **THEN** its `Debug` rendering does not print any `data` payload
- **AND** `data` is `None` for this path

### Requirement: WASM guest traps MUST remain processor errors

Real traps SHALL keep their existing classification: a guest panic
(`WasmError::GuestPanic`), a wasmtime trap (`WasmError::Trap`), an epoch
timeout (`WasmError::Timeout`), or an out-of-memory fault
(`WasmError::OutOfMemory`) SHALL map to `CamelError::ProcessorError`, never to
`Business`. The WIT
`timeout` case SHALL keep its current mapping to
`WasmError::GuestPanic("guest timeout")`; it SHALL NOT be promoted to the
business variant.

#### Scenario: guest trap still becomes a processor error

- **WHEN** a guest traps with `unreachable` and the host classifies the
  wasmtime error
- **THEN** the host produces a trap-class `WasmError`
- **AND** `From<WasmError> for CamelError` yields `CamelError::ProcessorError`,
  not `CamelError::Business`

#### Scenario: guest timeout keeps its current mapping

- **WHEN** a guest returns the WIT `timeout` case
- **THEN** the host produces `WasmError::GuestPanic("guest timeout")`
- **AND** `From<WasmError> for CamelError` yields `CamelError::ProcessorError`

