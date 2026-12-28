## ADDED Requirements

### Requirement: WebSocket upgrade authorization

For a server-mode `ws:`/`wss:` path whose compiled plan is
`AccessMode::Authorized(policy)`, the WebSocket transport SHALL evaluate the
plan's own policy against an admission Exchange after authentication and
before the protocol upgrade. The admission Exchange SHALL be a strict subset
of a frame Exchange: an empty body, headers only `CamelWsPath` and
`CamelWsRemoteAddress` (no `CamelWsConnectionKey` and no copied upgrade
request headers), and the kernel-minted carrier installed via
`install_carrier`. A `Granted` decision SHALL allow the upgrade. A `Denied`
decision or an unknown/future decision SHALL reject the upgrade with HTTP 403
Forbidden, SHALL NOT complete the upgrade, and SHALL NOT register the
connection in `WsConnectionRegistry`. An `Err(e)` from `evaluate` SHALL be
rendered through `ws_upgrade_auth_error` (401 for `Unauthenticated`, 403 for
`Unauthorized`, 503 for `AuthProviderUnavailable`, 500 otherwise). `Public`
and `Authenticated` plans SHALL perform no policy evaluation at upgrade.
Every policy kind (including `permission`, `ref`, and `wasm`) SHALL be
evaluated at upgrade; a request-dependent policy that cannot decide on the
empty admission Exchange denies and the connection is refused. The per-frame
`SecurityPolicyLayer` SHALL remain in place for inbound client messages that
become Exchanges: on `ws:` the policy runs once at upgrade (admission, empty
body) and again on each inbound frame. An upgrade authorization denial SHALL
increment `e:ws:authz` (distinct from `e:ws:authn`) and SHALL emit a warn log
without principal claims.

#### Scenario: valid token lacking required role is rejected at upgrade

- **GIVEN** a `ws:` route with an `Authorized` plan whose policy requires
  role `otro`, and a provider that mints a principal without `otro` for a
  valid token
- **WHEN** a client presents that token in a declared credential source
  (cookie) to the upgrade
- **THEN** the upgrade receives HTTP 403 Forbidden and the protocol upgrade
  does not complete

#### Scenario: valid token with the required role upgrades

- **GIVEN** the same route and a provider principal carrying role `otro`
- **WHEN** a valid token is presented at the upgrade
- **THEN** the upgrade completes with HTTP 101 Switching Protocols

#### Scenario: role-rejected connection never receives a broadcast

- **GIVEN** the same route and a token lacking `otro` that was rejected with
  403 at upgrade
- **WHEN** a producer on the same path sends with `CamelWsSendToAll=true`
- **THEN** the path's connection registry has zero entries and no client
  socket receives the message

#### Scenario: Authenticated plan performs no policy evaluation at upgrade

- **GIVEN** a `ws:` route with an `Authenticated` plan and a valid token
  whose principal carries no roles
- **WHEN** the client presents the token at the upgrade
- **THEN** the upgrade completes with HTTP 101 Switching Protocols and the
  policy is never evaluated

#### Scenario: request-dependent policy denies on the admission Exchange

- **GIVEN** a `ws:` route with an `Authorized` plan whose policy depends on
  request content (default `is_request_independent() == false`) and denies
  when evaluated against the empty admission Exchange
- **WHEN** a valid token is presented at the upgrade
- **THEN** the upgrade is rejected with HTTP 403 Forbidden and no connection
  is registered

#### Scenario: admission Exchange is a frame-Exchange subset

- **GIVEN** a `ws:` route with an `Authorized` plan whose policy records the
  Exchange it receives, and an upgrade request carrying additional handshake
  headers
- **WHEN** a valid token is presented at the upgrade
- **THEN** the recorded Exchange has an empty body, exactly the `CamelWsPath`
  and `CamelWsRemoteAddress` headers (no `CamelWsConnectionKey`, no copied
  upgrade request headers), and the kernel-minted carrier installed

#### Scenario: provider unavailability during policy evaluation maps to 503

- **GIVEN** a `ws:` route with an `Authorized` plan whose policy evaluation
  returns `CamelError::AuthProviderUnavailable`
- **WHEN** a valid token is presented at the upgrade
- **THEN** the upgrade is rejected with HTTP 503 Service Unavailable

## MODIFIED Requirements

### Requirement: Typed auth-provider unavailability propagation

The system SHALL propagate auth-provider unavailability (JWKS, introspection, or token
endpoint unreachable/failing) as a typed `CamelError::AuthProviderUnavailable` variant
across the kernel boundary, and the WebSocket and gRPC transports SHALL select the denial
status by matching that variant — never by inspecting the error message text. The
WebSocket upgrade rejection mapper SHALL additionally map
`CamelError::Unauthorized` to HTTP 403 Forbidden by variant, alongside the 401
`Unauthenticated` and 503 `AuthProviderUnavailable` mappings.

#### Scenario: Typed mapping at the kernel boundary

- **GIVEN** an `AuthError::ProviderUnavailable(detail)` raised inside camel-auth
- **WHEN** it is converted into `CamelError` via the `From` impl
- **THEN** the result is `CamelError::AuthProviderUnavailable` carrying the detail, not a
  `ProcessorError` with an embedded magic string

#### Scenario: WebSocket denial maps to 503 by variant

- **GIVEN** WebSocket handshake authentication fails with `CamelError::AuthProviderUnavailable`
- **WHEN** the upgrade is rejected by `ws_upgrade_auth_error`
- **THEN** the HTTP response status is 503 Service Unavailable, selected by variant match
  with no string inspection of the error message

#### Scenario: WebSocket denial maps to 403 by variant

- **GIVEN** a WebSocket upgrade policy denial produces `CamelError::Unauthorized`
- **WHEN** the upgrade is rejected by `ws_upgrade_auth_error`
- **THEN** the HTTP response status is 403 Forbidden, selected by variant match
  with no string inspection of the error message

#### Scenario: gRPC denial maps to UNAVAILABLE by variant

- **GIVEN** gRPC per-request authentication fails with `CamelError::AuthProviderUnavailable`
- **WHEN** the error is mapped by `auth_error_to_status`
- **THEN** the `tonic::Status` code is `unavailable`, selected by variant match with no
  string inspection of the error message

#### Scenario: Wording independence

- **GIVEN** an `AuthProviderUnavailable` whose detail text is arbitrary (including text
  that does not contain any fixed marker substring)
- **WHEN** the error reaches the WebSocket or gRPC transport's denial mapping
- **THEN** the status is still 503 / UNAVAILABLE — a wording change alone can never
  degrade the denial to 500 / INTERNAL

#### Scenario: Error-handler catch compatibility

- **GIVEN** a `CamelError::AuthProviderUnavailable` flowing through route error handling
- **WHEN** `doTry` catch-by-variant matching consults `CamelError::variant_name()` and
  the error is classified via `CamelError::classify()`
- **THEN** `variant_name()` reports `"ProcessorError"` (same aliasing as
  `ProcessorErrorWithSource`) and `classify()` reports `"processor"`, so existing
  ProcessorError catch handlers keep matching exactly as before the change

#### Scenario: Other processor errors keep the internal status

- **GIVEN** authentication fails with a generic `CamelError::ProcessorError` unrelated to
  provider availability
- **WHEN** the error reaches the WebSocket or gRPC transport's denial mapping
- **THEN** the status is 500 Internal Server Error / INTERNAL as before
