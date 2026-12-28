## ADDED Requirements

### Requirement: Server-mode upgrade authorization order

In server mode (`ws:`/`wss:` paths), the WebSocket upgrade handler SHALL
evaluate request admission in the order: origin check, then authentication
(`401` on a missing or invalid credential, `503` on provider unavailable),
then authorization (`403` on a denied policy), then the protocol upgrade. No
policy evaluation SHALL run for a request that fails origin or authentication.
For an `Authorized` plan the plan policy SHALL be evaluated once at upgrade
against the admission Exchange (empty body, `CamelWsPath` and
`CamelWsRemoteAddress` headers, carrier installed) before the upgrade is
started; a denied or failed evaluation SHALL reject the HTTP upgrade and
SHALL NOT register the connection in the path's `WsConnectionRegistry`.
Every registered connection SHALL have passed the path's authorization
policy, so server-push targets (`CamelWsSendToAll`, the default broadcast,
and keyed sends) SHALL be limited to admitted connections. The per-frame
`SecurityPolicyLayer` SHALL continue to evaluate every inbound frame that
becomes an Exchange.

#### Scenario: origin rejection precedes authentication

- **GIVEN** a `ws:` route with a compiled `Authorized` security plan and a
  restricted `allow_origin`
- **WHEN** a client attempts an upgrade from a disallowed origin with a
  valid credential
- **THEN** the response is HTTP 403 for the origin and the policy is never
  evaluated

#### Scenario: missing or invalid credential is rejected before authorization

- **GIVEN** a `ws:` route with an `Authorized` plan
- **WHEN** an upgrade presents no credential or an invalid credential
- **THEN** the response is HTTP 401 and the policy is never evaluated

#### Scenario: provider unavailability is rejected before authorization

- **GIVEN** a `ws:` route with an `Authorized` plan and a provider that fails
  as unavailable
- **WHEN** an upgrade presents a credential the provider cannot validate
- **THEN** the response is HTTP 503 and the policy is never evaluated

#### Scenario: authorization denial precedes the upgrade

- **GIVEN** a `ws:` route with an `Authorized` plan whose policy denies the
  presented principal
- **WHEN** the upgrade is evaluated
- **THEN** the response is HTTP 403, the 101 upgrade never completes, and no
  connection is inserted into the path's `WsConnectionRegistry`

#### Scenario: admitted client reaches the 101 upgrade

- **GIVEN** a `ws:` route with an `Authorized` plan whose policy grants the
  presented principal
- **WHEN** the upgrade is evaluated
- **THEN** the response is HTTP 101 Switching Protocols

#### Scenario: server push reaches admitted connections only

- **GIVEN** one admitted and one authorization-rejected client on the same
  `ws:` path
- **WHEN** a producer sends with `CamelWsSendToAll=true`
- **THEN** only the admitted client's socket receives the message and the
  rejected client never established a connection

### Requirement: Server-mode admission state consistency

The WebSocket server mode SHALL keep a path's connection registry, path
config, compiled security plan, and dispatch entry consistent through
admission: all path state SHALL be published before the dispatch entry that
makes the path reachable, and the dispatch entry SHALL be removed before the
path's security plan, config, and registry are removed. Start and stop SHALL
hold the dispatch write guard across all of the path's binding updates (and
removals), so a reader holding the dispatch read guard never observes a
mixed binding — new config, plan, or registry paired with an old dispatch
sender. The upgrade handler SHALL snapshot the path's binding (dispatch
sender, config, compiled plan, connection registry) under the dispatch read
guard before authentication, release the guard for authentication, and
verify the same binding under the guard when registering the connection. The
path's dispatch sender SHALL identify the binding. A path with a dispatch
entry never appears without its compiled plan and a protected path
(non-`Public` plan) is never admitted as `Public`. An in-flight upgrade whose
binding was removed or replaced SHALL NOT register in either the old or the
replacement registry and SHALL NOT receive server pushes. This applies to
first admission only; re-authorization of established sockets (token expiry,
hot-reload policy swap) is out of scope.

#### Scenario: start publishes the plan before the dispatch entry

- **GIVEN** a `ws:` route with an `Authorized` plan being started
- **WHEN** an upgrade races with the start
- **THEN** it either observes the path as absent (404) or observes the
  dispatch entry together with the compiled plan; it never observes the
  dispatch entry without the plan

#### Scenario: stop removes the dispatch entry before the plan

- **GIVEN** a started `ws:` route with an `Authorized` plan being stopped
- **WHEN** an upgrade races with teardown
- **THEN** it either observes the path as absent (404) or observes the
  dispatch entry together with the compiled plan; it never observes the
  dispatch entry after the plan is removed

#### Scenario: binding snapshot never observes a mixed binding

- **GIVEN** a path whose binding (config, plan, registry, dispatch sender) is
  being published or removed under the dispatch write guard
- **WHEN** the upgrade handler snapshots the binding under the dispatch read
  guard concurrently
- **THEN** the snapshot is either entirely the old binding, entirely the new
  binding, or absent; it never pairs an old dispatch sender with a new
  config, plan, or registry

#### Scenario: stale upgrade does not enter a replacement binding

- **GIVEN** an upgrade in flight for a path whose binding is replaced (new
  config, plan, dispatch sender, and registry) after the upgrade passed
  admission
- **WHEN** the upgrade completes the protocol handshake
- **THEN** the connection is not registered in the old or the replacement
  registry and receives no server push
