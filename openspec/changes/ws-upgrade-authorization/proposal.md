# Proposal: ws-upgrade-authorization

## Why

A `from: ws:` route whose compiled plan is `AccessMode::Authorized(policy)`
authenticates the token at upgrade but never evaluates the policy before
connecting. The socket is admitted and registered in `WsConnectionRegistry`,
so a client holding any valid token from the route's provider receives server
pushes (`CamelWsSendToAll`, keyed send, default broadcast) without holding the
required roles or scopes. Inbound frames are still denied per exchange by the
pipeline layer, but the open socket leaks every pushed message.

This is a regression from v0.32.0 (403 at upgrade) introduced by `60ae4b3c6`
(v0.33.0 kernel-plan routes) and `6a615a156` (v0.34.0 all ws routes). It
affects v0.33.0 through v0.76.0-rc.2 and blocks the final v0.76.0 release.
Target release: v0.76.0-rc.3. bd: `rc-kbfp1` (bug, P1, security/regression).
Ruling: `.opencode/fleet/inbox/reference/ruling-eopus-ws-roles-2026-12-28.md`.

Second gap: the `credential_sources` documentation and `security` spec name
only gRPC as lacking carryable sources, while route compilation also rejects
`query_param` on `ws:` and `mcp:` and `cookie` on `grpc:`.

## What Changes

- `crates/components/camel-ws/src/lib.rs`: in `dispatch_handler`, after
  `kernel_authenticate` returns `Ok(carrier)`, evaluate the plan's own policy
  for `AccessMode::Authorized(policy)` against an admission Exchange (empty
  body, `CamelWsPath` and `CamelWsRemoteAddress` headers only, carrier
  installed). `Denied` or unknown decision → 403, no upgrade, no registry
  insert. `Err(e)` → `ws_upgrade_auth_error(&e)`. Extend
  `ws_upgrade_auth_error` with `Unauthorized → 403 Forbidden`. Add the
  `e:ws:authz` metric and a warn log without principal claims. `Public` and
  `Authenticated` plans unchanged. The per-frame `SecurityPolicyLayer` stays.
- New tests in `crates/components/camel-ws/tests/ws_upgrade_authorization_test.rs`
  (T1-T5) plus an in-crate unit test `ws_upgrade_error_unauthorized_is_403`;
  tests are written first. Baseline outcomes at `8ed0be3e8` are recorded in
  the red-baseline evidence: T1, T3, T5a, T5b and the unit test fail red; T2
  and T4 are expected-green regression guards.
- Admission-state consistency and binding identity in
  `crates/components/camel-ws/src/lib.rs`: publish the path's security plan
  before the dispatch entry in `finish_start`, remove the dispatch entry
  first in `stop` (both holding the dispatch write guard across all binding
  updates/removals), snapshot the path binding (dispatch sender, config,
  plan, registry) under the dispatch read guard in `dispatch_handler`, and
  verify the same binding under the guard before registering the connection
  in `ws_handler`. A stale in-flight upgrade cannot enter a replacement
  registry.
- Spec deltas in this change directory: `security-kernel` (ADDED WebSocket
  upgrade authorization; MODIFIED typed status mapping), `ws-component`
  (ADDED upgrade authorization order and admitted-only push targets),
  `security` (MODIFIED route-declared credential sources with explicit
  per-transport non-carryable sources).
- `crates/components/camel-ws/CONTEXT.md` and three docs pages
  (`docs/src/services/auth.md`, `docs/src/yaml-dsl/route-structure.md`,
  `docs/src/yaml-dsl/route-level-config.md`): admission + per-frame rule,
  per-transport source restrictions, 403-at-upgrade behavior.

Explicitly excluded: `enforce_dispatch` changes (stays a route-binding check
per ADR-0061 Rule 1), policy evaluation moved into camel-auth, registry
principal/roles state, token-expiry or hot-reload policy-swap lifetime, the
residual ticket `rc-6rhvr`. No other crates, no canonical spec edits, no ADRs,
no CI changes.

## Acceptance criteria

- An `Authorized` WS upgrade evaluates the plan policy on the admission
  Exchange and rejects `Denied` with HTTP 403 before upgrade and registry
  insertion; `Authenticated` and `Public` plans are unchanged.
- A path with a dispatch entry always observes its compiled security plan
  through admission and teardown; a protected path is never admitted as
  `Public` in a publication-order window.
- T1-T5 integration tests, the stale-binding regression, and the
  `ws_upgrade_auth_error(Unauthorized)` unit test pass, with the red-baseline
  transcript recorded (T1, T3, T5a, T5b, the stale-binding regression, and the
  unit test red at `8ed0be3e8`; T2 and T4 green guards). The stale-binding
  regression pauses in the provider's `authenticate_bearer` (reachable on both
  baseline and fixed code), not in the policy, which baseline never evaluates
  at upgrade.
- Spec deltas (security-kernel, ws-component, security), CONTEXT.md and the
  three docs pages are updated in this change.
- `cargo test -p camel-component-ws`, the touched-crate lanes, and
  `bash scripts/gates-local.sh` exit 0; mission parks at the merge gate.

## Risk budget

- Acceptable: a request-dependent policy that cannot decide on an empty body
  denies the upgrade (fail closed); operators see failed handshakes where a
  misconfigured client previously connected. No configuration change.
- Out of bounds: changing the `enforce_dispatch` contract, moving policy
  evaluation out of the transport boundary into camel-auth, adding
  registry principal state, changing `Public`/`Authenticated` behavior, or
  altering the per-frame denial semantics.
