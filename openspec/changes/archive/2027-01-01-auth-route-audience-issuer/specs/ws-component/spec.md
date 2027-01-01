## MODIFIED Requirements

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
(retained and compared with `Arc::ptr_eq`), and the plan's
`audience_binding` as the single binding identity — there is no fallback
to the resolved provider entry's binding. Present audience bindings SHALL
compare as order- and duplicate-insensitive sets within the authentication
snapshot only; an absent binding
(`None`) and a present empty binding (`Some(empty)`) SHALL NOT be
equivalent. That set normalization SHALL NOT extend to the plan
fingerprint or to `enforce_dispatch`: both compare the raw binding with
exact equality, so an in-place publication that only reorders or duplicates
the plan's audience vector yields a different plan fingerprint, re-checks
the connection, and fails the exact binding equality against the admitted
carrier, closing it with 1008. `provider_ref` SHALL compare exactly; a different provider
entry instance SHALL NOT be equivalent, even with equal content. A context
whose plan `audience_binding` is absent while its resolved provider entry
declares an audience binding is inconsistent: the authentication snapshot
SHALL be absent for that context (fail closed), the upgrade handler SHALL
refuse that upgrade with 401 Unauthorized before credential extraction and
authentication (`camel_auth::kernel_authenticate` is not reached) and SHALL
register no connection, and re-check treats an established connection's
snapshot as non-equivalent to it. A
connection's admitted snapshot SHALL be taken from the admission context
before authentication and SHALL NOT be overwritten afterwards.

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
whose raw plan fields are equal and whose provider entry instance is the
same — SHALL remain open and continue to receive server pushes. The plan comparison SHALL retain the compared policy `Arc`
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
- **WHEN** the provider entry changes or the path policy is published in
  place with a plan whose `provider_ref` or raw `audience_binding` differs
  from the admitted plan binding (the plan's `audience_binding` is the
  effective binding; there is no provider fallback, and an order-only
  reordering is not equivalent)
- **THEN** the non-equivalent connection closes with close code 1008 and is
  removed from the registry

#### Scenario: plan audience override masking a provider binding tightening

- **GIVEN** an established connection admitted under a protected plan whose
  present empty audience binding (`Some(empty)`) is its binding identity
  while its resolved provider entry declares a non-empty audience binding
- **WHEN** the path policy is published in place with `audience_binding:
  None` and the same provider entry
- **THEN** the provider binding is not inherited; the published context is
  inconsistent, its authentication snapshot is absent, and the connection
  closes with close code 1008 and is removed from the registry

#### Scenario: in-place audience reordering closes the connection with 1008

- **GIVEN** an established connection admitted under a protected plan whose
  raw audience binding is `["api", "web"]`
- **WHEN** the path policy is published in place with the same audiences
  reordered to `["web", "api"]` and the same provider entry
- **THEN** the plan fingerprint changes and the dispatch exact-binding check
  fails, so the connection closes with close code 1008 and is removed from
  the registry (set normalization applies only to the authentication
  snapshot, not to dispatch equality)

#### Scenario: reloading an established connection into an inconsistent context closes it with 1008

- **GIVEN** an established connection admitted under a consistent protected
  plan whose binding matches its provider entry
- **WHEN** the path policy is published in place with a context whose plan
  `audience_binding` is absent while its resolved provider entry declares an
  audience binding
- **THEN** the connection closes with close code 1008 and is removed from
  the registry

#### Scenario: inconsistent plan-absent bound-provider admission fails closed

- **GIVEN** a path whose security context has a plan with `audience_binding:
  None` and a provider entry that declares an audience binding
- **WHEN** a client attempts an upgrade with a valid credential
- **THEN** the upgrade is rejected with 401 Unauthorized and no connection is
  registered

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
