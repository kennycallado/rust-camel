# Proposal: mcp-tasks-extension

## Why

Long-running tool dispatches over MCP force hosts to hold a blocking request
until the route replies or the server dispatch timeout fires. The MCP
`Tasks` extension (`io.modelcontextprotocol/tasks`, SEP-2663) lets a server
answer such calls with a durable task handle the host polls for the final
result. Our MCP server surface pins protocol revision `2026-07-28`, for which
the extension has a stable, published specification; the owner approved
adoption (bd `rc-zlsc6`) after the executor prerequisite landed (`cc744de79`).
Without it, a host that needs to kick off a minutes-long export or batch job
has no protocol-sanctioned way to do so against a rust-camel MCP server.

## What Changes

- `camel-component-mcp` (server role only) gains an opt-in Tasks extension:
  advertisement in `server/discover` capabilities, task creation for
  config-allowlisted long-running tools, `tasks/get` polling, `tasks/cancel`
  and `tasks/update` methods, TTL-based retention, and a per-server live-task
  cap.
- Task cancellation maps onto the existing per-dispatch cancel token: the
  server releases the reply receiver, the tool bridge drops its
  `send_and_wait` future, and the route stops at its next step boundary
  (the same abandonment contract the dispatch timeout uses). No second
  cancellation mechanism is introduced.
- Task ownership is bound to the authenticated caller at creation; task
  access from a different caller is answered like an unknown task.
- The canonical `mcp-component` spec gains delta requirements. Existing
  scenarios are preserved verbatim.

Explicitly excluded (the `2026-07-28` document does not define them for this
surface): `tasks/list` (removed in this revision by design), mid-task
`input_required` elicitations, `notifications/tasks` subscriptions, and any
producer-side (client role) task support.

## Acceptance criteria

- Capability negotiated and off by default; a server without the config
  behaves exactly as today (pinned by a wire test).
- Task lifecycle end to end over the wire: create, poll, complete, fail,
  cancel, expire — every state transition the document mandates has a wire
  test.
- Cancelling a task cancels the underlying dispatch through the existing
  token; the route stops at its next step boundary.
- A task for a hidden or unauthorized tool is never created (authentication
  runs first).
- TTL and the per-server cap are enforced and tested; the cap falls back to
  synchronous execution instead of failing the call.
- Every wire shape traces to a quoted passage of
  `specification/2026-07-28/tasks.md` (ext-tasks) — quoted in `design.md`.

## Risk budget

- Resource reads and non-allowlisted tools keep their exact current behavior
  (shared code path untouched when the gate is off).
- The change touches one crate, one layer; no new dependencies (rmcp 3.9
  already ships the SEP-2663 server runtime).
- Out of bounds: protocol changes to existing methods, touching
  `scripts/xtask/**`, camel-sql, or transacted routes.
