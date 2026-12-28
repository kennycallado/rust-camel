# Design: ws-upgrade-authorization

## Approach

Restore upgrade-time authorization inside the kernel model, in
`dispatch_handler` of `crates/components/camel-ws/src/lib.rs`. The route's
own policy comes from the compiled plan: `AccessMode::Authorized(policy)`
already carries the `Arc<dyn SecurityPolicy>` produced by
`compile_route_security_plan`; no component-local policy logic is added.

The authorization applies to server-mode `ws:`/`wss:` path upgrades whose
compiled plan is `AccessMode::Authorized`. The per-frame `SecurityPolicyLayer`
applies to inbound client messages that become Exchanges.

After `camel_auth::kernel_authenticate` returns `Ok(carrier)`:

- `AccessMode::Public` — unchanged (no extraction, no policy).
- `AccessMode::Authenticated` — unchanged (authentication only; the carrier is
  installed on the connection and stamped on every frame Exchange).
- `AccessMode::Authorized(policy)` — build an **admission Exchange** and call
  `policy.evaluate(&mut ex, &AuthContext { principal: &carrier, transport:
  TransportId::Ws })`:
  - Admission Exchange shape: a strict subset of a frame Exchange, with an
    empty body (`CamelMessage::new(CamelBody::Empty)`). Headers only
    `CamelWsPath` and `CamelWsRemoteAddress`; no `CamelWsConnectionKey` (the
    connection key is minted only after upgrade in `ws_handler`); no copied
    upgrade request headers (a frame Exchange carries no handshake headers
    either). The kernel carrier is installed with
    `camel_auth::install_carrier(&mut ex, &carrier)`. Copying handshake
    headers would let a client pick a `permission` resource/action that it
    cannot set per frame.
  - `AuthorizationDecision::Granted { .. }` → continue to upgrade.
  - `AuthorizationDecision::Denied { .. }` → HTTP 403 Forbidden; no upgrade,
    no registry insert.
  - Any other decision (the enum is `#[non_exhaustive]`) → HTTP 403 fail
    closed, the same treatment as the pipeline `SecurityPolicyLayer`.
  - `Err(e)` → `ws_upgrade_auth_error(&e)`.

Every policy kind is evaluated at upgrade, including `permission`, `ref`, and
`wasm`. The admission request is the request that grants the push
subscription; a content-dependent policy that cannot decide on an empty body
denies and the connection is refused (fail closed). The per-frame
`SecurityPolicyLayer` remains for inbound frames. Documented rule: on `ws:`
the policy runs once at upgrade (admission, empty body) and again on each
inbound frame.

`ws_upgrade_auth_error` gains one arm and stays the single rendering site:

```text
CamelError::Unauthorized(_)            => 403 "Forbidden"
CamelError::Unauthenticated(_)         => 401 (unchanged)
CamelError::AuthProviderUnavailable(_) => 503 (unchanged)
_                                      => 500 (unchanged)
```

`Denied` is rendered by constructing `CamelError::Unauthorized(..)` and
routing it through the same mapper (same idiom as the HTTP
`pipeline_error_to_reply`). The denial path increments
`runtime.metrics().increment_errors(&route_id, "e:ws:authz")`, distinct from
`e:ws:authn`, and logs at `warn!` with the path and subject only — no
principal claims. Error outcomes from `evaluate` share the `e:ws:authz`
increment and the `ws_upgrade_auth_error` mapping.

### Admission-state consistency and binding identity

An upgrade must never be admitted as `Public` because its path's security
plan is missing while its dispatch entry exists, and an in-flight upgrade
must never attach to a replacement binding (new config, plan, sender, or
registry for the same path) after the path was stopped and re-registered.
The admission state (`dispatch` entry, `path_policies` plan, `path_configs`,
and the path's `WsConnectionRegistry`) is published, snapshotted, and removed
in one consistent order:

- `finish_start`: while holding the `dispatch` write guard, insert the
  connection registry, `path_configs`, `path_policies`, and finally the
  `dispatch` entry. The dispatch entry is the admission gate and goes last,
  and the write guard is held across all of the binding updates.
- `stop`: while holding the `dispatch` write guard, remove the `dispatch`
  entry FIRST, then `path_policies`, `path_configs`, and the connection
  registry. The write guard is held across all of the binding removals.

The write guard spanning all binding updates (and removals) on both paths
means a reader holding the read guard never observes a mixed binding — new
config, plan, or registry paired with an old dispatch sender — so
`same_channel` verifies the binding atomically.
- `dispatch_handler`: under the `dispatch` read guard, resolve the path
  entry and snapshot the **binding**: the dispatch sender (`env_tx`), the
  path config, the security context (plan + providers), and the connection
  registry `Arc`. Release the guard before authentication; use the
  snapshotted config and plan for the rest of the admission. The dispatch
  sender is the binding identity (a fresh channel per `finish_start`;
  `mpsc::Sender::same_channel` compares identity).
- `ws_handler` (post-upgrade registration): take the `dispatch` read guard,
  verify the path's current dispatch sender is `same_channel` as the
  snapshotted binding sender, and, while holding the guard, insert the
  connection into the snapshotted registry. On a mismatch (binding removed
  or replaced) return without registering and without spawning push state;
  the socket closes and cannot enter either the old or the replacement
  registry. Use the snapshotted config and env sender — no second lookup by
  path.

This covers first admission only; re-authorization of already-established
sockets (token expiry, hot-reload plan swap) stays out of scope (`rc-6rhvr`).

### Server push

Connection-admission authorization is sufficient. The registry is per path
and the security plan is per path, so every sender in a path's registry has
passed that path's policy. `WsConnectionRegistry` gains no principal or
roles state. Residuals (token expiry, hot-reload policy swap, per-frame
denial not closing the socket) are out of scope (`rc-6rhvr`).

`enforce_dispatch` is not changed: it remains a route-binding check per
ADR-0061 Rule 1. Policy evaluation is not moved into camel-auth.

## Affected crates

- `camel-component-ws`:
  - `src/lib.rs`: `dispatch_handler` authorization branch plus binding
    snapshot under the dispatch read guard, `ws_upgrade_auth_error` 403 arm,
    `ws_handler` binding-verified registration, `finish_start` / `stop`
    publication order, in-crate unit test.
  - `tests/`: new `ws_upgrade_authorization_test.rs` (T1-T5 and the stale
    upgrade regression).
  - `CONTEXT.md`: admission + per-frame rule and source restriction wording.
- `docs`: `docs/src/services/auth.md`,
  `docs/src/yaml-dsl/route-structure.md`,
  `docs/src/yaml-dsl/route-level-config.md` (per-transport source
  restrictions; 403 at upgrade on ws).
- This change directory only for canonical spec deltas (security-kernel,
  security, ws-component).

## Architecture boundaries

The change stays inside the component transport boundary. The policy trait,
`AuthContext`, `AuthorizationDecision`, and `RouteSecurityPlan` are
`camel-api` types; the carrier comes from `camel-auth`; the pipeline
`SecurityPolicyLayer` is untouched. No service (`camel-auth`) or runtime
(`camel-core`) contract changes, no new public API, no cross-crate
dependency.

## Testing

New integration file `crates/components/camel-ws/tests/ws_upgrade_authorization_test.rs`.
Harness: a real `WsConsumer::with_server_registry` on an isolated
`ServerRegistry`, a pre-bound `TcpListener`, `Consumer::set_security_context`
with a plan + provider registry, and `start_with_listener`; the provider
mints principals with and without role `otro`; the cookie credential source is
used. The test reads the path's live `WsConnectionRegistry` through the
server state returned by the registry (`get_or_spawn` on the same port
returns the shared state whose `registries` map is the path registry). The
producer is a real `WsComponent` endpoint producer
(`create_producer(NoopRuntimeObservability, &ProducerContext::default())`):
`start_with_listener` publishes the same registry into the producer-facing
global index under `(127.0.0.1, port, path)`, so a send with
`CamelWsSendToAll=true` snapshots that registry. Before broadcasting, the
test waits (bounded `tokio::time::timeout` loop, no free sleeps) until the
registry length reaches the expected admitted count.

Tests and baseline outcomes (initial baseline at `8ed0be3e8`, before the fix):

- **T1** `ws_authorized_role_missing_rejected_403_no_broadcast` — RED at
  baseline: token without `otro` currently upgrades 101 and registers.
  After fix: HTTP 403; producer broadcast with `CamelWsSendToAll=true`;
  registry `len()` is 0 and no client socket receives the message.
- **T2** `ws_authorized_role_present_upgrades_and_receives_broadcast` — GREEN
  guard at baseline: token with `otro` → 101, admitted client receives the
  `CamelWsSendToAll` broadcast.
- **T3** `ws_authorized_mixed_clients_broadcast_reaches_admitted_only` — RED
  at baseline: both clients currently upgrade. After fix: rejected client
  gets 403, admitted gets 101, broadcast reaches only the admitted client.
- **T4** `ws_authenticated_plan_without_roles_still_upgrades` — GREEN guard
  at baseline: `Authenticated` plan with a token without roles → 101 and the
  placeholder policy's evaluate counter is 0.
- **T5a** `ws_authorized_request_dependent_policy_denies_403` — RED at
  baseline (currently 101): request-dependent stub policy (default
  `is_request_independent() == false`) that captures the admission Exchange
  and denies → 403. Asserts the captured Exchange: `Body::Empty`; header
  name set EXACTLY `{CamelWsPath, CamelWsRemoteAddress}` (no
  `CamelWsConnectionKey`, no copied handshake headers); the kernel carrier
  is installed (`read_carrier` returns the minted principal).
- **T5b** `ws_authorized_policy_provider_unavailable_maps_503` — RED at
  baseline (currently 101): stub policy returning
  `CamelError::AuthProviderUnavailable` during `evaluate` → 503.
- **Stale-binding regression**
  `ws_stale_upgrade_does_not_register_into_replacement_binding` — RED at
  baseline (today `ws_handler` re-looks up the path registry and inserts into
  the replacement). The deterministic gate is reachable on BOTH baseline and
  fixed code: the pause is in the provider (`TokenAuthenticator`), not in the
  policy — baseline `8ed0be3e8` never calls `policy.evaluate` at upgrade, so
  a policy gate would time out before reaching registration. Drive
  `dispatch_handler` with a real listener, an `Authorized` plan, and a stub
  authenticator whose `authenticate_bearer` signals a probe and awaits a
  release gate. Once the gate is reached: take the test-only dispatch write
  guard (bounded), release authentication, and await HTTP 101 under timeout
  while holding the guard; then, still holding the guard, replace ALL FOUR
  binding entries (registry, path config, `path_policies` with a fresh
  counting plan, dispatch sender last) and drop the guard. Replacing after
  admission (HTTP 101) is deliberate: the baseline holds a `path_policies`
  read guard across `kernel_authenticate().await`, so replacing while
  authentication is paused would deadlock the red run. A single bounded
  concurrent check observes socket closure and replacement-registry
  population: if a replacement sender appears it attempts the broadcast and
  fails on registration; a text frame received also fails. Assert the
  connection closes without registering (`new_registry.len() == 0`,
  `old_registry.len() == 0`) with both registry lengths in the failure
  diagnostic. Baseline: the stale upgrade registers into the replacement
  registry and stays open, so the test fails red.
- Unit test (in-crate `lib.rs` tests):
  `ws_upgrade_error_unauthorized_is_403` — RED at baseline (currently 500).

Tests obey `lint-no-free-port`, `lint-no-raw-http-test-server`,
`lint-test-sleep`, and `lint-unbounded-wait`: real listener bound to
`127.0.0.1:0`, no free-port helpers, bounded `tokio::time::timeout` waits,
no bare sleeps.

## Alternatives considered

- Move policy evaluation into `enforce_dispatch` (camel-auth): rejected.
  `enforce_dispatch` is the route-binding check per ADR-0061 Rule 1 and has
  no Exchange to evaluate against. A shared `kernel_authorize` helper is a
  possible follow-up, not required for rc.3.
- Filter senders by principal inside the registry: rejected. The registry
  and plan are per path; admission-time authorization suffices and avoids
  state with no consumer (`rc-6rhvr` tracks the residual lifetime work).
- Copy upgrade request headers into the admission Exchange: rejected. Client
  controlled handshake headers could steer a `permission`/`ref` policy,
  diverging from the per-frame Exchange.
- Skip request-dependent policies at upgrade (MCP catalog precedent):
  rejected. The upgrade is the request that grants the push subscription;
  fail closed is correct.
