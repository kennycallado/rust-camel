# Proposal: ws-connection-lifetime

## Why

The 2026-12-28 e_opus ruling (`ruling-eopus-ws-roles-2026-12-28.md` §3)
recorded three residuals from the upgrade-authorization fix, tracked as
`rc-6rhvr`:

1. A server-mode WebSocket connection admitted at upgrade outlives its token
   `exp`. The carrier is fixed at connect, no connection deadline exists, and
   the socket keeps receiving server pushes (`CamelWsSendToAll`, default
   broadcast, keyed sends) after the token expires.
2. A path's compiled security plan can change at runtime, but existing
   connections admitted under the old plan are not re-evaluated; if the new
   plan is stricter, those sockets remain push targets.
3. Per-frame policy denial deliberately keeps the socket open (content-
   dependent denials are per message). This is accepted behavior, not a
   defect; it must be recorded in the component docs/CONTEXT instead of
   being left implicit.

A read-only audit of gRPC server-streaming for the same authn-without-policy
gap is part of the change.

## What Changes

- Server-mode connection lifetime: record a connection deadline at upgrade
  from the admission principal's `exp` claim (when present) and from an
  optional `maxConnectionLifetimeMs` / `max_connection_lifetime_ms` config
  (default `0` = unlimited; absent deadline when neither applies). At the
  deadline the server removes the connection from `WsConnectionRegistry`
  and closes the socket with WebSocket 1008 (Policy Violation) when the
  writer is idle and the sink accepts the close frame within 1 s; an
  in-flight write or a blocked sink is disconnected without 1008.
- Runtime path-policy change (in-place publication through
  `WsAppState::publish_path_policy` on a live binding; ordinary route file
  reload keeps stop/start 1001 teardown): connections are re-evaluated
  against the path's current `SecurityContext`. When the plan no longer
  admits the connection's principal (or an `Authenticated`/`Authorized`
  plan replaces a `Public` admission, or the provider entry or effective
  audience binding differs from admission — including a provider-only
  change behind identical plan fields), the connection leaves the registry
  and closes under the same close contract. Connections that still satisfy
  the current plan — including a semantically equivalent replacement plan
  with the same provider entry — remain open. The first publication on a
  legacy (unplanned) path marks it managed.
- Per-frame denial behavior is preserved and documented as accepted.
- Docs/CONTEXT (`camel-ws/CONTEXT.md`, `camel-ws/README.md`, and the ws
  paragraph in `docs/src/services/auth.md`) record lifetime bounds,
  policy-change closure, and the accepted per-frame residual.
- Spec deltas (`ws-component`) normate connection lifetime and policy-change
  closure; the admission-state consistency text drops its "out of scope"
  sentence for established sockets.
- gRPC server-streaming audit result is recorded in the design and park.

Explicitly excluded: ADR edits, other crates, release-note/CHANGELOG edits,
any change to `enforce_dispatch`, pipeline `SecurityPolicyLayer`, per-frame
denial semantics, or the accepted `query_param` restrictions.

## Acceptance criteria

- A connection whose token carries `exp` leaves the registry at the
  deadline and, with an idle writable sink, closes with code 1008.
- `maxConnectionLifetimeMs` closes a connection (1008 on an idle writable
  sink) when it is earlier than `exp`; with neither deadline present the
  connection stays open.
- Replacing a path's policy with a stricter plan, or changing only the
  provider entry behind identical plan fields, closes non-satisfying
  connections (1008 on an idle writable sink); a plan that still admits the
  connection (or an equivalent plan with the same provider entry) leaves it
  open.
- Per-frame denial still keeps the socket open; a regression test pins it.
- The gRPC server-streaming audit records file/line evidence and a
  follow-up recommendation (no gRPC code changes).
- Spec deltas validate with `openspec validate --strict`; ws suite, touched
  lanes, and `scripts/gates-local.sh` exit 0.

## Risk budget

- Acceptable: a policy change is observed within one re-check tick (1 s);
  the close decision (registry removal) follows within that tick plus the
  2 s evaluation episode budget; socket teardown adds at most the 1 s close
  deadline. A re-evaluation that errors or times out closes the socket
  (fail closed). Re-registering a provider entry with equal content closes
  protected sockets on that provider (fail closed; the carrier cannot be
  re-validated without the credential).
- Out of bounds: allowing a socket to survive a deadline or a denying plan
  change; changing public `WsPathConfig`/`WsAppState` field layout (external
  literal constructors), breaking existing ws tests, or editing ADRs.
