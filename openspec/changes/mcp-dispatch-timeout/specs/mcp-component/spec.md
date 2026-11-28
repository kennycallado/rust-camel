# mcp-component Specification

## ADDED Requirements

### Requirement: Server dispatch timeout bounds and cancels each route dispatch

The MCP server role SHALL bound one route dispatch — a `tools/call` or
`resources/read` sent to its route and the await of its one-shot reply —
by a configurable server dispatch timeout, and SHALL cancel the route
exchange when the bound expires.

The server config SHALL accept `dispatch_timeout_secs`: an integer number
of whole seconds, minimum 1, default 10. The TOML surface is consistent
with the existing server keys. The rationale for the default: 10 seconds
matches the repository's consumer-side await-bound order of magnitude
(the `camel-mqtt` consumer joins its event-loop task with a 10-second
timeout at stop), and
it is deliberately shorter than the `direct:` default dispatch timeout
(30 seconds) because an MCP host polls a tool with its own client-side
timeout and expects a prompt structured answer; a route slower than the
bound is cancelled at its next step boundary instead of answering into a
dropped reply channel.

When the bound expires the server SHALL cancel the route exchange — the
per-dispatch cancellation contract a `direct:` caller timeout follows: the
in-flight step finishes, later steps do not run. A dropped reply alone is
not enough: the route MUST NOT keep working after the caller gave up. The
trigger is the adapter dropping its reply receiver: the bridge cancels
whenever that happens, and the bound expiring is the case this change
wires. A client disconnect alone does not drop the receiver (rmcp 3.9.0
lets an in-flight request handler finish), so a disconnected client's
dispatch is cancelled when the bound expires, not at the disconnect.
Cancellation rides the exchange's existing dispatch-cancellation marker
(`CamelDispatchCancel`); the server introduces no second cancellation
mechanism. The base contract's shutdown rule is unchanged: once the route's
consumer-lifetime token is cancelled, a dropped wait is shutdown-driven and
the ADR-0043 drain grace governs the exchange.

The client SHALL receive the existing structured timeout error (an
`internal_error` naming the route and the dispatch timeout). No new error
code is introduced. A route answering inside the bound SHALL be unaffected:
the reply disarms the cancellation marker and the exchange completes
normally.

#### Scenario: dispatch timeout defaults to ten seconds

- **GIVEN** a server configuration that omits `dispatch_timeout_secs`
- **WHEN** the config deserializes
- **THEN** `dispatch_timeout_secs` is `10`

#### Scenario: dispatch timeout rejects zero and negative

- **GIVEN** a server configuration declaring `dispatch_timeout_secs = 0`
- **WHEN** the config deserializes
- **THEN** the error names `dispatch_timeout_secs` with
  `dispatch_timeout_secs must be at least 1 (got 0)`
- **GIVEN** a server configuration declaring `dispatch_timeout_secs = -1`
- **WHEN** the config deserializes
- **THEN** the error names `dispatch_timeout_secs` with
  `dispatch_timeout_secs must be an integer number of seconds of at least 1`

#### Scenario: expired dispatch cancels the route exchange

- **GIVEN** a server with `dispatch_timeout_secs = 1` whose tool route
  keeps the dispatched exchange busy longer than the bound while a test
  holds a clone of the dispatch-cancellation token taken from the
  dispatched exchange's envelope
- **WHEN** the bound expires and the client receives the timeout error
- **THEN** the dispatch-cancellation token cloned from the dispatched
  exchange's envelope is cancelled

#### Scenario: expired resource dispatch cancels the route exchange

- **GIVEN** a server with `dispatch_timeout_secs = 1` whose resource route
  keeps the dispatched exchange busy longer than the bound while a test
  holds a clone of the dispatch-cancellation token taken from the
  dispatched exchange's envelope
- **WHEN** the bound expires and the client receives the timeout error
  naming the resource
- **THEN** the dispatch-cancellation token cloned from the dispatched
  exchange's envelope is cancelled

#### Scenario: expired dispatch does not run later steps

- **GIVEN** a server with `dispatch_timeout_secs = 1` whose tool route
  runs a real two-step route: a first step gated on a test signal, and a
  counting second step
- **WHEN** the bound expires, the client receives the timeout error, and
  the test then releases the gated first step
- **THEN** the counting second step never ran and the client received the
  timeout error

#### Scenario: route answering inside the bound is unchanged

- **GIVEN** a server with `dispatch_timeout_secs = 5` whose tool route
  answers within the bound
- **WHEN** the client calls the tool
- **THEN** the client receives the route's answer, and the
  dispatch-cancellation token cloned from the dispatched exchange is not
  cancelled after the reply

#### Scenario: dispatch timeout is read from config

- **GIVEN** a server with `dispatch_timeout_secs = 1` whose tool route
  keeps the envelope and never replies
- **WHEN** the client calls the tool
- **THEN** the client receives the timeout error within a `timeout_wait`
  bound below 10 seconds — the configured value, not the 10-second
  default, drove the expiry

#### Scenario: conflicting dispatch timeout on a shared bind is rejected

- **GIVEN** a listener exists for a bind whose config declares
  `dispatch_timeout_secs = 5`
- **WHEN** a second server config targeting the same bind declares
  `dispatch_timeout_secs = 10`
- **THEN** the registration is rejected with
  `conflicting bind '<bind>': dispatch_timeout_secs differs from the existing shared listener`
