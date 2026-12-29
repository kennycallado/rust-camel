## ADDED Requirements

### Requirement: Server-mode connection lifetime

A server-mode `ws:`/`wss:` connection SHALL carry a connection deadline
computed at admission from the authenticated principal's `exp` claim and
from the endpoint's optional `maxConnectionLifetimeMs` URI parameter /
`max_connection_lifetime_ms` component config (default `0` = unlimited).
`exp` SHALL be interpreted only when it is a non-negative JSON integer
number of Unix seconds; a non-integer or negative `exp` contributes no token
deadline. Deadline arithmetic (wall-clock conversion and monotonic
addition) SHALL be checked or saturating and SHALL NOT panic: an already-past
`exp` SHALL yield a deadline of now, an unrepresentable wall-clock value or
monotonic addition SHALL omit that bound, and subsecond wall-clock precision
SHALL be preserved. When both a token deadline and a configured lifetime are
present the earlier applies. At the deadline the server SHALL close the
socket with WebSocket close code 1008 (Policy Violation) and SHALL remove the
connection from the path's `WsConnectionRegistry` at the close decision. The
deadline SHALL stay live while an inbound frame dispatch or an async policy
re-evaluation is pending; a full route channel SHALL NOT postpone it.

The close decision SHALL be linearized by a per-connection gate: the server
SHALL set the connection closed under that gate, SHALL initiate NO
application write that starts after the gate closes (queued pushes are
dropped), and SHALL remove the registry key immediately. If an application
write was in flight at the decision, the writer SHALL abandon it and drop
the sink (disconnect; no close frame interleaved mid-frame). If the writer
is idle, 1008 SHALL be sent when the sink accepts it within a bounded close
deadline; a blocked idle sink SHALL be disconnected instead. Bytes already
handed to TCP before the decision may still arrive at the peer. A connection
whose deadline is already due at admission SHALL NOT be registered and SHALL
close with 1008. When neither an `exp` claim nor a positive configured
lifetime is present the connection SHALL have no lifetime deadline and
existing behavior SHALL be unchanged. In the scenarios of this requirement,
"closes with close code 1008" means the close decision removed the
connection from the registry and the writer was idle with a sink that
accepted the close frame within the bounded close deadline; otherwise the
same decision yields a disconnect without 1008 (see the in-flight write
scenario).

#### Scenario: exp claim closes the connection with 1008 at the deadline

- **GIVEN** a server-mode `ws:` route with an `Authenticated` plan and a
  valid token whose principal claims carry an integer `exp` in the future
- **WHEN** the connection is established and the deadline becomes due
- **THEN** the server closes the connection with close code 1008 and the
  path's `WsConnectionRegistry` no longer contains the connection

#### Scenario: max_connection_lifetime closes earlier than exp

- **GIVEN** a server-mode `ws:` route configured with
  `maxConnectionLifetimeMs=1000` and a token whose `exp` is far in the
  future
- **WHEN** one second of connection lifetime elapses
- **THEN** the server closes the connection with close code 1008 before the
  token `exp` would have expired and removes it from the registry

#### Scenario: no deadline when neither exp nor configured lifetime is present

- **GIVEN** a server-mode `ws:` route with no `maxConnectionLifetimeMs`
  configured and a principal whose claims carry no `exp` (or a non-integer
  `exp`)
- **WHEN** time elapses on an open connection
- **THEN** the connection stays open, remains in the registry, and still
  receives server pushes

#### Scenario: already-expired admission never becomes push-eligible

- **GIVEN** a server-mode `ws:` route and a valid token whose integer `exp`
  is already in the past at admission
- **WHEN** the client connects
- **THEN** the connection is never inserted into the registry and closes
  with close code 1008

#### Scenario: deadline stays live while the route channel is blocked

- **GIVEN** an established connection whose route channel is full so the
  next inbound frame dispatch is pending
- **WHEN** the connection deadline becomes due
- **THEN** the pending dispatch is dropped and the connection closes with
  close code 1008 and leaves the registry

#### Scenario: no application write starts after the close decision

- **GIVEN** an established connection with application pushes queued and
  the connection deadline becomes due
- **WHEN** the writer next polls
- **THEN** the gate is closed before any new application send starts, queued
  pushes are not written, and either the 1008 close frame is sent on an idle
  sink within the bounded close deadline or the sink is dropped (disconnect)

#### Scenario: in-flight application write disconnects instead of 1008

- **GIVEN** an established connection whose writer has an application
  write in flight at the close decision
- **WHEN** the connection deadline becomes due
- **THEN** the writer abandons the write, drops the sink without sending a
  close frame, and the connection is removed from the registry

### Requirement: Server-mode path security policy change closure

The WebSocket component SHALL observe in-place changes to a path's
`WsAppState.path_policies` entry for each established server-mode
connection, observing the change within one re-check tick (1 s). Supported
in-place policy publication SHALL go through
`WsAppState::publish_path_policy`, which holds the path's dispatch write
guard around the update, returns `false` without writing when the path has
no dispatch entry or no connection registry, and otherwise marks the path's
binding managed before it writes the plan. Admission snapshot, registration
verification, and registry insertion SHALL hold the dispatch read guard so
that comparison and insertion are atomic relative to every supported
publication. Registration SHALL verify that the path's current plan
fingerprint matches the plan used during upgrade authentication and that
the current authentication snapshot is equivalent to the one taken before
authentication, and SHALL refuse registration (no registry insert) and
close with 1008 on a mismatch. Provider registry mutation does not take the
dispatch guard; a provider change racing registration SHALL be detected by
the first re-check tick.

A managed path is a path whose binding `finish_start` published with a
compiled security context, or that received any `publish_path_policy`
publication; only a later start without a security context clears the
marker. A managed path SHALL NOT admit a new connection while its
`path_policies` entry is absent (fail closed, 403). A legacy unplanned
endpoint (never managed) SHALL keep the existing Public pass-through.

The authentication snapshot of a protected (`Authenticated` or
`Authorized`) plan SHALL consist of the plan's `provider_ref`, the
`Arc<ProviderEntry>` it resolves to in the context's provider registry
(retained and compared with `Arc::ptr_eq`), and the **effective** audience
binding, defined as the kernel rule in `camel_auth::kernel_authenticate`:
the plan's `audience_binding` when `Some` (including `Some(empty)`, which
suppresses fallback), otherwise the resolved provider entry's
`audience_binding`. `provider_ref` SHALL compare exactly; effective
audience bindings SHALL compare as order- and duplicate-insensitive sets
(absent and empty sets are equivalent); a different provider entry
instance SHALL NOT be equivalent, even with equal content. A connection's
admitted snapshot SHALL be taken from the admission context before
authentication and SHALL NOT be overwritten afterwards.

For an established connection, an absent policy entry, an absent plan, or a
`Public` plan SHALL NOT close the connection (consumer stop owns teardown),
and these observations SHALL NOT overwrite the admitted snapshot — a
protected → absent/Public → identical protected sequence retains a
still-valid carrier.

On every re-check tick whose current plan is protected, whether or not the
plan fingerprint changed, the connection SHALL resolve the current
authentication snapshot against the current context's providers and SHALL
close with WebSocket close code 1008 when it has no carrier, when the
providers or the provider are missing (fail closed), or when the current
snapshot is not equivalent to the admitted snapshot (the existing carrier
cannot be re-authenticated or re-bound without the credential). When the
snapshots are equivalent and the plan fingerprint differs from the last
observed one, the connection SHALL be checked with `enforce_dispatch` plus,
for `Authorized`, the plan policy `evaluate` against an empty admission
Exchange carrying `CamelWsPath`, `CamelWsRemoteAddress`, and the stored
principal. An evaluation episode starts when the first differing
fingerprint is observed and carries one bounded 2 s budget: a superseding
snapshot detected during evaluation SHALL abort the in-flight evaluation
and evaluate the latest snapshot within the episode's remaining budget
(repeated replacements SHARE the budget and SHALL NOT extend it). A
timeout, budget exhaustion, evaluation error, `Denied`, or any
non-`Granted` decision SHALL close the connection with code 1008. An
evaluation result SHALL be applied only if the current plan fingerprint
still equals the evaluated snapshot and the current authentication snapshot
is still equivalent to the admitted snapshot; a stale result SHALL be
discarded (a stale grant SHALL NEVER keep the socket open) and the current
snapshot judged under the remaining budget. A granted decision under the
current snapshot SHALL keep the connection open and record the new
last-observed plan snapshot while retaining the admitted snapshot.

The revocation close decision (registry key removal and gate close, under
the same per-connection gate/cutoff contract as the connection lifetime)
SHALL occur within at most one tick (1 s) plus the 2 s episode budget;
socket teardown adds at most the bounded close deadline (1 s). A policy
closure SHALL initiate no application write starting after the gate closes
and SHALL follow the lifetime close contract (1008 when idle and accepted
within the bound, otherwise disconnect). It SHALL increment `e:ws:authz`
and emit a warning log without principal claims. Connections that still
satisfy the new plan — including a semantically equivalent replacement plan
with the same provider entry — SHALL remain open and continue to receive
server pushes. The plan comparison SHALL retain the compared policy `Arc`
instance (no bare-address identity reuse). This requirement covers in-place
publication on a live binding; ordinary route file reload retains its
stop/start teardown (close code 1001). In the scenarios of this
requirement, "closes with close code 1008" means the close decision removed
the connection from the registry and the writer was idle with a sink that
accepted the close frame within the bounded close deadline; otherwise the
same decision yields a disconnect without 1008.

#### Scenario: swap to a stricter role plan closes the connection with 1008

- **GIVEN** a server-mode `ws:` route with an `Authorized` plan requiring
  role `otro` and a connected client whose token principal holds `otro`
- **WHEN** the path policy is published in place with an `Authorized` plan
  requiring a role the principal does not hold
- **THEN** within one re-check tick plus the evaluation budget the
  connection closes with close code 1008 and is removed from the path's
  `WsConnectionRegistry`

#### Scenario: Public-to-protected swap closes the connection with 1008

- **GIVEN** an established connection admitted under a `Public` plan (no
  carrier)
- **WHEN** the path policy is published in place as an `Authenticated` or
  `Authorized` plan
- **THEN** the connection closes with close code 1008 and is removed from
  the registry

#### Scenario: provider or effective audience binding change closes the connection

- **GIVEN** an established connection admitted under a protected plan
- **WHEN** the path policy is published in place with a plan whose
  `provider_ref` or effective audience binding is not equivalent to the
  admitted binding (an order-only audience reordering is equivalent and
  does not close)
- **THEN** the non-equivalent connection closes with close code 1008 and is
  removed from the registry

#### Scenario: plan audience override masking a provider binding tightening

- **GIVEN** an established connection admitted under a plan whose
  `Some(empty)` audience binding suppresses a non-empty provider fallback
- **WHEN** the path policy is published in place with `audience_binding:
  None`, which inherits the non-empty provider binding
- **THEN** the effective binding differs and the connection closes with
  close code 1008

#### Scenario: protected-absent-protected sequence keeps a valid carrier

- **GIVEN** an established connection admitted under a protected plan
- **WHEN** the path policy entry is removed (or replaced by a `Public`
  plan) and later restored to the identical protected plan
- **THEN** the connection remains open throughout because the original
  admitted binding is retained

#### Scenario: equivalent policy replacement leaves the connection open

- **GIVEN** an established connection admitted under an `Authorized` plan
- **WHEN** the path policy is published in place with a semantically
  equivalent plan that still grants the connection's principal
- **THEN** the connection remains open, stays in the registry, and still
  receives server pushes

#### Scenario: absent policy entry leaves an established connection open

- **GIVEN** an established connection on a managed path whose policy entry
  is removed without removing the dispatch entry
- **WHEN** the next re-check tick runs
- **THEN** the connection remains open and registered

#### Scenario: managed path with a missing plan rejects a new admission

- **GIVEN** a managed path (its published binding carried a security
  context) whose `path_policies` entry is absent while the dispatch entry
  remains
- **WHEN** a client attempts a new upgrade
- **THEN** the upgrade is refused with 403 and no connection is registered;
  a legacy unplanned path (no security context ever published) still passes
  through as Public

#### Scenario: stuck policy evaluation exhausts the episode budget and closes 1008

- **GIVEN** an established connection whose path policy is published in
  place with a plan whose `evaluate` does not complete
- **WHEN** the 2 s evaluation episode budget expires
- **THEN** the connection closes with close code 1008, is removed from the
  registry, and no new application write starts

#### Scenario: replacement during a pending evaluation is not bypassed by a stale grant

- **GIVEN** a policy evaluation in flight for plan A that would grant the
  connection
- **WHEN** plan B is published before the evaluation resolves
- **THEN** the in-flight evaluation is superseded, the stale result for
  plan A is discarded, and the connection is judged against plan B within
  the shared episode budget

#### Scenario: plan replaced during authentication refuses registration

- **GIVEN** an upgrade that authenticated against plan A
- **WHEN** plan B is published under the dispatch write guard before the
  connection registers
- **THEN** registration comparison under the dispatch read guard fails, the
  connection is not inserted into the registry, and closes with close code
  1008

#### Scenario: provider-only change behind identical plan fields closes the connection

- **GIVEN** an established connection admitted under a protected plan whose
  `provider_ref` resolves to provider entry E
- **WHEN** a context with identical plan fields is published in place whose
  providers resolve that `provider_ref` to a different entry (for example
  one with a tighter audience binding), or `register` replaces E in the same
  provider registry without any publication
- **THEN** within one re-check tick the connection leaves the registry and
  closes with close code 1008

#### Scenario: provider replaced during authentication refuses registration

- **GIVEN** an upgrade whose authentication snapshot resolved provider
  entry E
- **WHEN** the provider registry replaces E before the connection registers
- **THEN** registration finds a non-equivalent authentication snapshot,
  the connection is not inserted into the registry, and it closes with
  close code 1008

#### Scenario: first publication on a legacy path marks it managed

- **GIVEN** a legacy unplanned path (started without a security context)
- **WHEN** a protected plan is published with
  `WsAppState::publish_path_policy` and its `path_policies` entry is later
  removed while the dispatch entry remains
- **THEN** a new upgrade is refused with 403 and no connection is
  registered; `publish_path_policy` on a path with no dispatch entry
  returns `false` and writes nothing

### Requirement: Per-frame policy denial keeps the connection open

A per-frame policy denial in the route's `SecurityPolicyLayer` SHALL NOT
close the server-mode WebSocket connection. Content-dependent denials are
per-message; the socket stays registered and continues to receive server
pushes. This is an accepted residual (no close-on-deny for inbound frames).

#### Scenario: denied inbound frame leaves the socket usable

- **GIVEN** a connected server-mode client admitted under an `Authorized`
  plan whose policy denies a non-empty frame body
- **WHEN** the client sends a frame and the policy evaluates to `Denied` on
  the resulting route Exchange
- **THEN** the connection is not closed, remains in the registry, and still
  receives a subsequent broadcast

## MODIFIED Requirements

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
path's dispatch sender SHALL identify the binding. Start and stop SHALL NOT
expose a dispatch entry without the compiled plan published with it: start
publishes the plan before the dispatch entry and stop removes the dispatch
entry before the plan. Between start and stop, live admission follows the
managed/legacy rules of "Server-mode path security policy change closure"
(a legacy unplanned path is Public pass-through; a managed path whose plan
entry is absent refuses new upgrades with 403). A protected path
(non-`Public` plan) is never admitted as `Public`. An in-flight upgrade
whose binding was removed or replaced SHALL NOT register in either the old
or the replacement registry and SHALL NOT receive server pushes. This
requirement governs first admission; established connections are bounded
by the connection lifetime and re-evaluated on path policy changes under
the "Server-mode connection lifetime" and "Server-mode path security policy
change closure" requirements. Live in-place policy publication SHALL take
the same dispatch write guard, and registration SHALL verify the plan
fingerprint and the authentication snapshot and insert the registry key
under the dispatch read guard.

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
