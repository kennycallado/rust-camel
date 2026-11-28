# Proposal: mcp-dispatch-timeout

## Why

The MCP server adapter bounds one dispatch (`tools/call`, `resources/read`)
with a hard-coded 10-second constant
(`crates/components/camel-component-mcp/src/adapter/server.rs:101`). The
rationale lives only in a code comment. Worse: when the bound fires, the
adapter drops its reply receiver and answers the client, but the route-side
bridge keeps awaiting `send_and_wait` — the route exchange keeps running
after the caller gave up. The cancellation plumbing that `direct:` caller
timeouts use (bd rc-29t24: a dropped `send_and_wait` future cancels the
exchange at the next step boundary) never engages on this path. bd:
rc-sqpqn (observer finding 4, 2026-11-26).

## What Changes

- `McpServerConfig` gains `dispatch_timeout_secs` (integer, minimum 1,
  default 10), TOML surface consistent with the existing server keys,
  documented in the `skills_root` style.
- `McpServerAdapter` carries the configured duration; `dispatch_bound`
  uses it instead of the constant. The rationale moves from the code
  comment into the spec.
- When the expiry drops the adapter's reply receiver, the consumer bridge
  (`spawn_tool_bridge` / `spawn_resource_bridge`) notices
  (`oneshot::Sender::closed()`) and drops its `send_and_wait` future — the
  existing dispatch-cancellation contract (rc-29t24), not a second
  mechanism: the in-flight step finishes, later steps do not run.
- The client keeps the existing structured timeout error (no new error
  code). A route answering inside the bound is unchanged.
- No DSL change: `dispatch_timeout_secs` is a TOML-only server key, like
  `skills_root`, `allowed_hosts`, and `security_policy` (the DSL `mcp:`
  block carries only `bind`, TLS, and the catalog caps today).

Affected crates: `camel-component-mcp` (code, tests, docs) plus `camel-test`
(one real-route test file).

## Acceptance criteria

- `dispatch_timeout_secs` deserializes as an integer ≥ 1, defaults to 10,
  rejects `0` and negative values.
- An expired dispatch cancels the route exchange: a test observes the
  dispatch cancel token, and a later step does not run.
- The client receives the existing timeout error shape.
- A route answering inside the bound completes normally, no cancellation.
- The configured value drives the bound.
- Reproduce-first: a test shows today's expiry leaving the route running
  before the fix.

## Risk budget

Small lane: one crate's code, one cross-crate test file, three doc files.
The cancellation contract itself (step-boundary
semantics, ADR-0043 drain grace) is already specced and tested in
`camel-core` (rc-29t24) — this change only wires the MCP expiry into it.
Out of bounds: new error codes, DSL surface, client-role timeouts
(`request_timeout_secs` is untouched).
