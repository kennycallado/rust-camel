## ADDED Requirements

### Requirement: MCP Tasks extension is an opt-in server capability

The MCP server SHALL accept an optional `tasks` block on `McpServerConfig`
carrying a non-empty `tools` allowlist, optional `ttl_ms` (default 300000,
minimum 1), optional `poll_interval_ms` (default 1000, minimum 1), and
optional `max_live_tasks` (default 64, minimum 1). When the block is absent,
the server SHALL NOT advertise the extension, SHALL answer `tasks/get`,
`tasks/update`, and `tasks/cancel` as unsupported methods, and SHALL serve
every `tools/call` synchronously exactly as before. When the block is
present, the server SHALL advertise
`extensions["io.modelcontextprotocol/tasks"]` with an empty settings object
in its `server/discover` capabilities. The server SHALL create a task only
for a `tools/call` naming an allowlisted tool whose caller declared the
extension in the request's per-request capabilities; the server SHALL return
error `-32021` (Missing Required Client Capability) to a non-declaring client
that invokes any `tasks/*` method. When the count of non-terminal tasks has
reached `max_live_tasks`, the server SHALL NOT create a task and SHALL serve
the call synchronously. The cap check and task creation SHALL be atomic, so
that concurrent calls never push the count past the cap. An allowlisted call
whose route bridge is unavailable SHALL be answered synchronously exactly as
today, and SHALL NOT create a task. The server SHALL NOT create a task for a hidden or
unauthorized tool: authentication and authorization gates run before task
creation and a denial is answered exactly as the synchronous path answers
it. The server SHALL NOT create tasks for `resources/read` or any
non-`tools/call` request.

#### Scenario: tasks extension is absent without config

- **GIVEN** a started MCP server whose configuration declares no `tasks`
  block
- **WHEN** a host issues `server/discover` and then `tasks/get` for any task
  id
- **THEN** the capabilities carry Tools and Resources and no
  `io.modelcontextprotocol/tasks` extension entry
- **AND** `tasks/get` answers method not found
- **AND** a `tools/call` to a registered tool returns the final
  `CallToolResult` directly (no `resultType: "task"` handle)

#### Scenario: tasks config advertises the extension

- **GIVEN** a server configuration with a `tasks` block allowlisting one
  registered tool
- **WHEN** a host issues `server/discover`
- **THEN** the capabilities carry
  `extensions["io.modelcontextprotocol/tasks"]` with an empty settings object

#### Scenario: a task is created only for an allowlisted declared call

- **GIVEN** a listener with the `tasks` block allowlisting tool `slow-export`
  but not tool `quick-add`
- **WHEN** a caller that declared the tasks extension calls `slow-export`,
  then calls `quick-add`
- **THEN** the `slow-export` reply is a `CreateTaskResult` with
  `resultType: "task"` and a fresh task id
- **AND** the `quick-add` reply is the final `CallToolResult` with no task id

#### Scenario: a non-declaring caller cannot reach the task surface

- **GIVEN** a listener with the `tasks` block configured
- **WHEN** a caller that did not declare the tasks extension sends
  `tasks/get`, `tasks/update`, or `tasks/cancel`
- **THEN** each request is answered with error code `-32021`

#### Scenario: cap saturation falls back to synchronous execution

- **GIVEN** a listener whose `tasks` block allows one live task and whose one
  in-flight task is still working
- **WHEN** a declaring caller calls the allowlisted tool again
- **THEN** the second call is answered synchronously with the final
  `CallToolResult` and no task id

#### Scenario: a hidden or unauthorized tool never creates a task

- **GIVEN** a listener with the `tasks` block allowlisting a tool whose route
  plan the caller cannot authenticate against
- **WHEN** the caller sends a declaring `tools/call` for that tool
- **THEN** the reply is the denial the synchronous path produces
- **AND** no task exists

#### Scenario: resource reads never create tasks

- **GIVEN** a listener with the `tasks` block configured and a registered
  resource
- **WHEN** a declaring caller sends `resources/read` for that resource
- **THEN** the reply is the resource content with no task id

### Requirement: MCP Tasks lifecycle over the wire

The server SHALL answer `tasks/get` for a known task with the task's current
detailed state: `working` with no payload fields while the dispatch runs,
`completed` with the `result` field carrying what the original
`tools/call` would have returned (including tool results with `isError`
true), `failed` only for protocol-level faults with a JSON-RPC error object
whose message is redacted per ADR-0097, and `cancelled` after a honored
cancellation. A `tasks/get` issued right after a `CreateTaskResult` SHALL
resolve for the returned id (durable creation), and the `tasks/get` and
`tasks/update` results SHALL carry `resultType: "complete"`. The server
SHALL stamp each task with an unguessable id, the
creation-time TTL from `ttl_ms`, and the suggested `poll_interval_ms`. The
server SHALL answer error `-32602` for an unknown task id on `tasks/get`,
and SHOULD answer the same on `tasks/update` and `tasks/cancel`. The server
SHALL answer `tasks/update` for a known task with an empty
acknowledgement (no outstanding input requests exist on this surface). The
server SHALL answer `tasks/cancel` for a known task with an empty
acknowledgement and settle the task `cancelled` once the runner releases the
dispatch, unless the dispatch already reached a terminal state, which is
then kept; `tasks/cancel` on an already-terminal task SHALL acknowledge
empty and leave the status unchanged. After the TTL elapses the server SHALL
mark an unfinished task `failed` with error code `-32603` and a generic
message, and after its retention window — one further `ttl_ms` after the
terminal transition, applied to every terminal task — SHALL discard the task
so `tasks/get` answers `-32602`.

#### Scenario: long-running dispatch reports working then completed

- **GIVEN** a registered allowlisted tool whose route replies only when the
  test releases it
- **WHEN** a declaring caller calls the tool, then polls `tasks/get` before
  and after releasing the route
- **THEN** the create reply is a task handle with status `working`
- **AND** the first poll reports status `working` with no `result` field
- **AND** the second poll reports status `completed` with the route's tool
  result in the `result` field

#### Scenario: a tool-level error completes the task

- **GIVEN** a registered allowlisted tool whose route replies with a
  projected failure (`isError` true)
- **WHEN** a declaring caller calls the tool and polls `tasks/get` after the
  route replies
- **THEN** the task reports status `completed`
- **AND** the `result` field carries the failure content with `isError` true

#### Scenario: a protocol fault fails the task

- **GIVEN** a registered allowlisted tool whose route drops its reply channel
  without answering
- **WHEN** a declaring caller calls the tool and polls `tasks/get` after the
  abandonment
- **THEN** the task reports status `failed`
- **AND** the `error` field carries code `-32603` with a generic message

#### Scenario: unknown task id is invalid params

- **GIVEN** a listener with the `tasks` block configured
- **WHEN** a declaring caller sends `tasks/get` with a never-issued task id
- **THEN** the reply is error code `-32602`

#### Scenario: cancel settles the task cancelled

- **GIVEN** an in-flight task whose route has not replied
- **WHEN** the owning caller sends `tasks/cancel` and then polls `tasks/get`
- **THEN** the cancel acknowledgement is empty
- **AND** the poll reports status `cancelled`

#### Scenario: task expires after the TTL

- **GIVEN** a listener whose `tasks` block sets a minimal `ttl_ms` and an
  allowlisted tool whose route never replies
- **WHEN** a declaring caller creates a task, waits past the TTL, and polls
  `tasks/get` before and after the retention window
- **THEN** the first post-TTL poll reports status `failed`
- **AND** the `error` field carries code `-32603`
- **AND** the route's reply channel is closed (TTL expiry released the
  dispatch through the same reply-receiver seam)
- **AND** the second poll answers error code `-32602`

### Requirement: MCP Tasks cancellation cancels the underlying dispatch

The server SHALL implement `tasks/cancel` by releasing the task's reply
receiver so the tool bridge abandons its in-flight `send_and_wait` future,
which cancels the dispatch's existing cancel token and stops the route at
its next step boundary. TTL expiry SHALL release the dispatch through the
same reply-receiver seam. The server dispatch timeout SHALL NOT bound a
task-mode dispatch — the task TTL replaces it — while the synchronous
fallback (gate off, non-allowlisted tool, undeclaring caller, or cap
saturation) keeps the dispatch timeout. The server SHALL NOT introduce a
second cancellation
mechanism, SHALL NOT use the `notifications/cancelled` notification for task
cancellation, and SHALL NOT push task notifications on this surface.

#### Scenario: cancel abandons the underlying dispatch

- **GIVEN** an in-flight task whose route holds the invocation without
  replying
- **WHEN** the owning caller sends `tasks/cancel`
- **THEN** the acknowledgement is empty
- **AND** the route's reply channel is closed (the dispatch was abandoned)
- **AND** the task settles `cancelled`

### Requirement: MCP Tasks follow caller authentication

The server SHALL bind each task to its creating caller: the route plan id and
the authenticated principal (none for a public route) recorded at creation.
For `tasks/get`, `tasks/update`, and `tasks/cancel`, the server SHALL
re-authenticate the caller against the recorded route plan and SHALL only
answer when the caller's authentication outcome matches the recorded one —
equality of the principal identity the kernel returns, with a public route
matching only a public outcome. If the recorded route plan no longer
resolves, the server SHALL answer `-32602` (fail closed). Any other caller
— including an unauthenticated one on a protected plan and a caller
authenticated as a different principal — SHALL receive the unknown-task
`-32602` error, indistinguishable from a nonexistent task id.

#### Scenario: task creation follows catalog authentication

- **GIVEN** a listener with the `tasks` block allowlisting a tool visible
  only to authenticated callers
- **WHEN** a caller whose credentials the route plan grants sends a declaring
  `tools/call`
- **THEN** the reply is a `CreateTaskResult`
- **AND** the same call without credentials receives the denial and creates
  no task

#### Scenario: a foreign caller cannot read or cancel a task

- **GIVEN** a task created by an authenticated caller on a protected route
- **WHEN** a different caller without valid credentials sends `tasks/get` and
  `tasks/cancel` for that task id
- **THEN** both requests answer error code `-32602`
- **AND** a caller authenticated as a different principal also receives
  `-32602`
- **AND** the task stays readable by its owner
