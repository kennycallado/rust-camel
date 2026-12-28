# Proposal: master-wrapped-security

## Why

GitHub AI Scan alert #7 (high, CWE-287, bd `rc-1or23`) found that a
`master:<lock>:http://…` route bypasses the ADR-0061 security kernel.
`compile_route_security_plan` classifies only the outer URI scheme, so the
`master:` route receives no plan. `MasterConsumer` does not forward a
security context to its delegate (it inherits the no-op
`set_security_context`), and `bind_key_from_uri` returns `None` for
`master:`, so the per-bind exposure gate is skipped. An `Authenticated`-only
declaration runs unauthenticated, an `Authorized` policy fails closed, and a
`0.0.0.0` delegate bind escapes the exposure acknowledgement. The
documented master component accepts any delegate consumer, including `http:`.

The pre-final v0.76.0 fix is small and fail-closed.

## What Changes

- `compile_route_security_plan` unwraps `master:<lock>:<delegate>` with the
  existing core wrapper helper (`effective_consumer_uri`). When the delegate
  is a server transport and the route declares any security (policy,
  authenticator, or provider), compilation fails with a route-naming error
  until security-context forwarding lands (separately filed as `rc-c19md`).
- A wrapped server route declaring no security compiles a `Public` plan for
  the delegate transport.
- `bind_key_from_uri` classifies the delegate URI, so the per-bind exposure
  gate and sibling aggregation apply to the delegate bind.
- A `master:` route over a loopback HTTP delegate with no security keeps
  working.
- Minimal doc note in `docs/src/components/master.md` for the fail-closed
  behavior.

Explicitly excluded: real `MasterConsumer::set_security_context` forwarding,
lifting the rejection, ordinary HTTP/WS/gRPC/MCP plan behavior changes,
canonical or archived spec edits, ADRs, `.github/**`, `.opencode/**`,
`flake.*`.

## Acceptance criteria

- A `master:lock:http://127.0.0.1:0/x` route with an `Authenticated`-only
  declaration fails route load with an error naming the route.
- A `master:lock:http://0.0.0.0:…` route without acknowledgment is rejected
  by the per-bind exposure gate naming the bind and route.
- A loopback `master:lock:http://127.0.0.1:…/x` route with no security still
  starts.
- Existing security-plan and unit tests stay green.

## Risk budget

Low. The change is fail-closed for wrapped server routes that declare
security, and adds an exposure gate to wrapped public binds. Non-wrapped
routes and non-server delegates keep current behavior.
