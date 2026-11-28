# Design: mcp-tasks-extension

## Authority

Every wire shape below traces to `specification/2026-07-28/tasks.md` in
`modelcontextprotocol/ext-tasks` (the stable snapshot matching our pinned
protocol revision `2026-07-28`), quoted verbatim. The overview page
(`modelcontextprotocol.io/extensions/tasks/overview`) defers to that document:
"The Tasks extension is specified in the ext-tasks repository."

## Approach

rmcp 3.9 (locked) already models SEP-2663 server-side: `Task`, `TaskStatus`,
`DetailedTask`, `CreateTaskResult`, `CallToolResponse::Task`, a
`ServerHandler` trait with `get_task`/`update_task`/`cancel_task`, dispatch
validation (`-32601` when the server does not advertise, `-32021` when the
client did not declare per-request), and a `TaskManager` runtime (UUIDv4 ids,
durable-before-return spawn, TTL sweep, cooperative cancel). We reuse it
inside `src/adapter/`, preserving the rmcp SDK confinement boundary.

### Document quotes behind each shape

- Extension identifier: "This extension is identified as:
  `io.modelcontextprotocol/tasks`." Advertisement: "No extension-specific
  settings are currently defined; an empty object indicates support." → the
  capability map carries `("io.modelcontextprotocol/tasks", {})`.
- Server-directed creation: "A server that has negotiated this extension
  **MAY** return `CreateTaskResult` in lieu of a standard result … at its own
  discretion and on a per-request basis." and "A server **MUST NOT** return
  `CreateTaskResult` to a client that did not include the extension
  capability on its request". rmcp enforces the MUST with `-32021`; our
  handler additionally consults `context.client_capabilities().supports_tasks()`
  to keep serving synchronously.
- Eligibility: "The following methods currently support task-augmented
  execution: `tools/call`." → resource reads never create tasks (structurally
  impossible: only `call_tool` is task-aware).
- Durability: "A server **MUST NOT** return `CreateTaskResult` until the task
  is durably created — that is, until a `tasks/get` for the returned
  `taskId` would resolve." → `TaskManager::spawn` inserts the entry before
  returning the seed.
- States: "working / input_required / completed / failed / cancelled";
  "`completed`, `failed`, and `cancelled` are terminal". We never enter
  `input_required` (no mid-task elicitation surface in this slice); the state
  machine implemented is `working → completed | failed | cancelled`, plus
  TTL expiry (see retention).
- Tool errors: "The `failed` status **MUST NOT** be used to represent
  non-JSON-RPC errors, such as a tool result that completed with
  `isError: true`." → a route reply projects through the existing bridge
  (`project_failure`, ADR-0097) into a `completed` task whose `result` is the
  `CallToolResult`; `failed` is reserved for protocol faults (route dropped
  its reply, TTL deadline) with `-32603` and a generic, redacted message.
- Cancellation: "On success, the server **MUST** acknowledge the request with
  an empty result." "Cancellation is **cooperative**." The
  `notifications/cancelled` "notification **MUST NOT** be used for task
  cancellation" — we implement no notification surface at all.
- Errors: "Invalid or nonexistent `taskId`: `-32602` (Invalid params)"
  (MUST for `tasks/get`, SHOULD for update/cancel); "Missing required client
  capabilities: `-32021`" (MUST for non-declaring clients on `tasks/get`,
  `tasks/update`, `tasks/cancel`).
- Ids: "Servers **MUST** generate them with sufficient entropy that a third
  party cannot enumerate or guess them." → TaskManager's UUIDv4.
- TTL: "The server may discard the task after the TTL elapses." and
  "servers **MAY** mark a task as failed at any point after the TTL elapses,
  and subsequently delete it at any time." → runner deadline fails the task
  at TTL; the manager retains one further window, then evicts; post-eviction
  `tasks/get` answers `-32602`.
- No list: "Because there is no `tasks/list`, a server cannot inadvertently
  leak the existence of one caller's tasks to another." → no list surface is
  implemented; the order's "get/list with pagination" expectation is not part
  of the `2026-07-28` contract (this order describes expectations, not the
  contract).
- Auth binding: "Servers **MUST** perform authentication and authorization
  checks on each task-related request to ensure that the client has
  permission to access a task."

### Config surface (gate)

`McpServerConfig` gains `tasks: Option<McpTasksConfig>` (default `None` =
extension off; `deny_unknown_fields` stays). Presence enables advertisement
and task creation, mirroring the `skills_root` opt-in precedent:

- `tools: Vec<String>` — allowlist of long-running tools (non-empty,
  validated at parse).
- `ttl_ms: u64` — task TTL, default 300_000, minimum 1.
- `poll_interval_ms: u64` — suggested poll interval, default 1_000, minimum 1.
- `max_live_tasks: usize` — live-task cap, default 64, minimum 1.

At the cap the server exercises its discretion ("MAY … at its own
discretion") and serves the call synchronously — creation is never failed.

### Lifecycle and cancellation mapping

`McpServerAdapter` gains `Option<Arc<TasksState>>` = `{ manager: TaskManager,
owner: Mutex<HashMap<taskId, (route_id, owner_tag)>>, allowed_tools, ttl_ms,
poll_interval_ms, max_live_tasks }`.

`call_tool` keeps today's order (resolve → readiness → schema → kernel authn)
and branches to task mode only when the gate is on, the tool is allowlisted,
and the client declared the extension. At the cap the server exercises its
discretion ("MAY … at its own discretion") and serves the call synchronously
— creation is never failed. The task future owns the invocation's
`reply_rx` and selects on `{ reply_rx, cancel_signal, ttl deadline }` — the
runner owns the TTL deadline because rmcp's manager has no background
sweeper; `tasks/cancel` → `TaskManager::cancel_task` records intent and
acks; the runner drops `reply_rx`, the tool bridge observes `reply.closed()`
and abandons its `send_and_wait` future, and the `ConsumerContext`-stamped
`DispatchCancellation` guard cancels the per-dispatch token — the route stops
at its next step boundary (ADR-0043; the same rc-29t24 abandonment seam the
dispatch timeout uses). No second cancellation mechanism exists.

Owner binding: creation stores the route plan id, the authenticated
principal tag (`format!("{provider_id}:{subject}")`; `None` for public
routes), and whether the route plan resolved at creation, in the side map;
the map stays bounded because every `tasks/*` call first drains entries the
manager no longer knows (`retain` on `get_task(id).is_ok()`) — entries are
never removed on a terminal transition, so the task stays owner-readable
through the retention window. `tasks/get`/`update`/`cancel`
re-run `kernel_authn` against the stored plan and require an owner match
(equality of the principal tag; public matches only public). Fail closed
with `-32602` ONLY when a plan existed at creation and no longer resolves;
never-planned routes authenticate through `kernel_authn`'s normal `Public`
answer. Any mismatch or denial answers `-32602` unknown-task,
indistinguishable from nonexistent (the document's cross-caller anti-leak
rationale).

`Mcp-Name` routing header: a client-side obligation for load-balanced
deployments; this server is single-instance and holds all task state
in-process, so no server-side handling is added.

## Affected crates

- `camel-component-mcp`: `config.rs` (gate + validation), `adapter/server.rs`
  (advertisement, call_tool branch, tasks/* methods, owner binding),
  `adapter/tasks.rs` (new: TasksState, runner future), wire tests.

## Architecture boundaries

Components layer only; no camel-api/camel-core changes, no DSL changes, rmcp
types stay confined to `src/adapter/`. Kernel authentication reuses the
existing per-invocation seam (0b1774dff catalog visibility; ADR-0097 error
projection).
