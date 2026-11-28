# Tasks: mcp-tasks-extension

Single delivery phase. Grouped by module. Every wire test below drives the
real listener (`McpServerRegistry::get_or_spawn`) over Streamable HTTP with
raw JSON POSTs carrying `_meta.io.modelcontextprotocol/protocolVersion =
"2026-07-28"`, mirroring `tests/skills_extension_test.rs`.

## camel-component-mcp / config

### Task 1.1: Tasks config gate on `McpServerConfig`

**Files:**
- `crates/components/camel-component-mcp/src/config.rs` (modified)

**Steps:**
1. Add `pub struct McpTasksConfig` (Deserialize, Clone, Debug, PartialEq,
   `#[serde(deny_unknown_fields)]`) with fields: `tools: Vec<String>`
   (required), `ttl_ms: u64` (default 300_000 via
   `default_tasks_ttl_ms`), `poll_interval_ms: u64` (default 1_000 via
   `default_tasks_poll_interval_ms`), `max_live_tasks: usize` (default 64
   via `default_max_live_tasks`).
2. Add `tasks: Option<McpTasksConfig>` to `McpServerConfig` with
   `#[serde(default, skip_serializing_if = "Option::is_none")]` so configs
   without the block deserialize exactly as before.
3. Extend `validate_server_policy` (or a sibling validation called from the
   same sites): reject an empty `tools` allowlist, `ttl_ms == 0`,
   `poll_interval_ms == 0`, and `max_live_tasks == 0`, each error naming the
   offending option and the server name (mirror the `max_tools must be at
   least 1` message style).
4. In the existing in-module `#[cfg(test)]` config tests module, add the
   tests below.

**Tests:**
- `tasks_block_absent_is_none` — setup: parse
  `{"bind": "127.0.0.1:9100"}` into `McpServerConfig`; assert
  `cfg.tasks.is_none()` (regression pin for requirement 1: no config =
  today's behavior).
- `tasks_block_parses_with_defaults` — setup: parse
  `{"bind":"127.0.0.1:9100","tasks":{"tools":["slow-export"]}}`; assert
  `tools == ["slow-export"]`, `ttl_ms == 300_000`,
  `poll_interval_ms == 1_000`, `max_live_tasks == 64`.
- `empty_tools_allowlist_rejected` — parse
  `{"bind":"127.0.0.1:9100","tasks":{"tools":[]}}` through the validation
  path; assert error message contains "tools".
- `zero_ttl_rejected` — `tasks.ttl_ms = 0`; assert the error names
  "ttl_ms".
- `zero_max_live_tasks_rejected` — `tasks.max_live_tasks = 0`; assert the
  error names "max_live_tasks".
- command: `cargo test -p camel-component-mcp --lib config`
- expected: fail before (unknown field `tasks` on `McpServerConfig` with
  `deny_unknown_fields`), pass after.

**Acceptance:**
- `cargo test -p camel-component-mcp --lib` passes.
- `cargo clippy -p camel-component-mcp -- -D warnings` exits 0.
- `cargo fmt --check -p camel-component-mcp` exits 0.

- [x] 1.1

## camel-component-mcp / adapter state + advertisement

### Task 1.2: `TasksState` and discover advertisement

**Files:**
- `crates/components/camel-component-mcp/src/adapter/tasks.rs` (new)
- `crates/components/camel-component-mcp/src/adapter/mod.rs` (modified)
- `crates/components/camel-component-mcp/src/adapter/server.rs` (modified)
- `crates/components/camel-component-mcp/src/registry.rs` (modified)

**Steps:**
1. Create `adapter/tasks.rs` with `pub struct TasksState`:
   `manager: rmcp::task_manager::TaskManager`, `allowed_tools:
   std::collections::HashSet<String>`, `ttl: Duration`,
   `poll_interval: Duration`, `max_live_tasks: usize`,
   `creation_gate: std::sync::Mutex<()>` (serializes cap-check + spawn so
   the cap is atomic), `owners: std::sync::Mutex<HashMap<String,
   TaskOwner>>` where `pub struct TaskOwner { route_id: String,
   principal_tag: Option<String>, planned: bool }`. Constructor
   `TasksState::new(config: &McpTasksConfig)` (imports
   `rmcp::model::TASKS_EXTENSION_ID` where needed). Module docs cite the
   design quotes (document is the authority). Declare the module as
   `pub(crate) mod tasks;` in `adapter/mod.rs` (boundary-test width).
   All `Mutex::lock` sites use `unwrap_or_else(|p| p.into_inner())`
   (repo norm — a poisoned lock must not panic the listener).
2. Add `tasks: Option<Arc<TasksState>>` to `McpServerAdapter` (next to
   `skills`), threaded from the listener spawn path in
   `McpServerRegistry::get_or_spawn` — the same construction site that
   builds `McpSkillCatalog` from `skills_root`; build `TasksState` from
   `McpServerConfig::tasks`. Thread it through BOTH `mcp_router` call
   sites in `registry.rs` (the two service-construction paths).
3. Change `fn capabilities(skills: bool)` to
   `fn capabilities(skills: bool, tasks: bool)`; when `tasks`, add
   `("io.modelcontextprotocol/tasks".to_owned(), serde_json::Map::new())`
   to the `ExtensionCapabilities` map so BOTH extension keys coexist when
   skills and tasks are configured together (do not replace the map —
   build the entry list, then `ExtensionCapabilities::from(vec)`) (empty
   settings object — the document: "No extension-specific settings are
   currently defined; an empty object indicates support."). Update
   `get_info` to pass `self.tasks.is_some()`.
4. Shared-bind conflict: extend the registry's `check_conflict` to treat
   a differing `tasks` declaration like the differing `skills_root`
   conflict — `existing.cfg.tasks != cfg.tasks` answers
   `McpError::Endpoint("conflicting bind '{bind}': tasks differs from the
   existing shared listener")` (mirror the skills conflict test in
   `tests/server_registry_test.rs`).
5. In-module `#[cfg(test)]` tests (server.rs or tasks.rs) for the
   advertisement predicate.

**Tests:**
- `capabilities_tasks_off_by_default` — setup: `capabilities(false,
  false)`; assert the extensions map is `None`.
- `capabilities_tasks_entry_when_configured` — setup:
  `capabilities(false, true)`; assert
  `extensions["io.modelcontextprotocol/tasks"]` exists and is an empty
  object; assert the skills entry is still absent.
- `capabilities_skills_and_tasks_coexist` — setup:
  `capabilities(true, true)`; assert BOTH
  `extensions["io.modelcontextprotocol/skills"]` (with
  `directoryRead: false`) and
  `extensions["io.modelcontextprotocol/tasks"]` (`{}`) are present.
- `tasks_conflict_rejected_on_shared_bind` (mirror in
  `tests/server_registry_test.rs`) — setup: listener running with one
  tasks declaration; action: start a second named server on the same bind
  with a different tasks block; assert the second start fails with the
  named conflict and the first listener keeps serving.
- command: `cargo test -p camel-component-mcp --lib` and
  `cargo test -p camel-component-mcp --test server_registry_test`
- expected: fail before (no `TasksState`, no `tasks` field), pass after.

**Acceptance:**
- `cargo test -p camel-component-mcp --lib` passes.
- `cargo clippy -p camel-component-mcp -- -D warnings` exits 0.
- rmcp types stay inside `src/adapter/`: no `rmcp::` substring anywhere
  outside `src/adapter/**`, doc comments included
  (`tests/rmcp_boundary_test.rs` raw-matches the source tree).

- [x] 1.2

## camel-component-mcp / task creation + runner

### Task 1.3: `call_tool` task branch and the task runner

**Files:**
- `crates/components/camel-component-mcp/src/adapter/server.rs` (modified)
- `crates/components/camel-component-mcp/src/adapter/tasks.rs` (modified)

**Steps:**
1. In `call_tool`, after the existing kernel-authn gate and before
   `dispatch_bound`, branch to task mode when ALL hold:
   `self.tasks` is `Some`, `state.allowed_tools.contains(&name)`, and
   `context.client_capabilities().is_some_and(|c| c.supports_tasks())`.
   Every other path keeps the synchronous flow byte-for-byte (gate off,
   non-allowlisted tool, undeclaring caller).
2. Task-mode creation, in order: (a) create the oneshot channel; (b) send
   the `McpToolInvocation` to `entry.sender` bounded by
   `tokio::time::timeout(self.dispatch_timeout, entry.sender.send(invocation))`
   — a send `Err` answers today's `tool_unavailable(&name)` and a timeout
   elapsed answers `internal_error("{label} route did not reply within the
   dispatch timeout")` (dispatch_bound's message), both synchronously, and
   NEITHER creates a task; (c)
   acquire `state.creation_gate.lock()` ONLY around the cap-check +
   spawn: if
   `state.manager.running_task_count() >= state.max_live_tasks`, RELEASE
   the gate first (no creation happens on this path), then await the
   reply with `tokio::time::timeout(self.dispatch_timeout, reply_rx)` and
   map the failure arms to `dispatch_bound`'s exact messages — dropped
   reply → `internal_error("{label} route dropped its reply")`, deadline
   elapsed → `internal_error("{label} route did not reply within the
   dispatch timeout")` (cap fallback — the send already succeeded, so only
   the wait is re-bounded; `dispatch_bound` itself stays untouched; the
   std MutexGuard must never be held across the await — it is `!Send` and
   trips `clippy::await_holding_lock` under `-D warnings`); else, under
   the gate, spawn via
   `state.manager.spawn(TaskOptions::new().with_ttl_ms(..)
   .with_poll_interval_ms(..), …)`, insert the owner record
   `(route_id, principal_tag, planned)` where `principal_tag` is
   `format!("{provider_id}:{subject}")` of the authenticated principal
   (`KernelAuthn::Public` → `None`) and `planned` records whether
   `security.plan_for(route_id)` resolved at creation; (d) return
   `Ok(CallToolResponse::Task(CreateTaskResult::new(seed)))`.
3. Implement `run_tool_task` in `tasks.rs` with three select arms
   (`biased;` with the reply arm first so a ready reply wins over the
   cancel/ttl timers):
   `reply = &mut reply_rx` → on `Ok(McpToolResult)` return
   `Ok(CallToolResult)` exactly like the synchronous path (same
   `content_block` conversion, `is_error` flag decides
   `CallToolResult::error/success`); on `Err(_)` (route dropped its
   reply) return `TaskExit::Error(ErrorData::internal_error("route dropped
   its reply", None))`. Arm `_ = ctx.cancelled()` → drop `reply_rx` FIRST
   (releases the dispatch — the bridge abandons `send_and_wait` and the
   per-dispatch token stops the route at its next step boundary), then
   return `Err(TaskExit::Cancelled)`. Arm `_ = tokio::time::sleep(state.ttl)`
   → return `TaskExit::Error(ErrorData::internal_error("task ttl elapsed",
   None))`.
4. In-module `#[cfg(test)]` tests in `tasks.rs` (tokio pause clock; the
   crate's dev-deps already carry `tokio` feature `test-util`).

**Tests:**
- `runner_completes_with_route_reply` — setup: oneshot pair + TaskManager;
  action: send `McpToolResult { content: text "done", is_error: false }`;
  assert the spawned operation's `tasks/get` state is `completed` and
  `result` carries the content.
- `runner_cancel_drops_reply_receiver` — setup: oneshot pair; action:
  flip the cancel signal (mirror `TaskContext::cancelled()` via the
  manager's `cancel_task`); assert `reply_rx` is dropped (sender
  `.closed()` resolves) and the task settles `cancelled`.
- `runner_ttl_fails_task` — setup: `TasksState` with `ttl_ms = 1`; action:
  hold the reply; assert the task reports `failed` with code `-32603` and
  the reply receiver was dropped (same seam as cancel).
- command: `cargo test -p camel-component-mcp --lib tasks`
- expected: fail before (no runner), pass after.

**Acceptance:**
- `cargo test -p camel-component-mcp --lib` passes.
- `cargo clippy -p camel-component-mcp -- -D warnings` exits 0.
- The synchronous path for gate-off servers is unchanged: `git diff` shows
  no behavioral edits before the task-mode branch.

- [x] 1.3

## camel-component-mcp / tasks methods + owner binding

### Task 1.4: `tasks/get`, `tasks/update`, `tasks/cancel` with owner binding

**Files:**
- `crates/components/camel-component-mcp/src/adapter/server.rs` (modified)
- `crates/components/camel-component-mcp/src/adapter/tasks.rs` (modified)

**Steps:**
1. Override `ServerHandler::get_task`, `update_task`, `cancel_task` on
   `McpServerAdapter`. When `self.tasks` is `None`, return
   `ErrorData::method_not_found::<M>()` (matches rmcp's
   `validate_tasks_capability` which answers `-32601` when the server does
   not advertise; the framework already runs that validation before our
   methods — the override only fires when the gate is on).
2. Owner check helper in `tasks.rs`:
   `verify_owner(state, security, task_id, headers) -> Result<(),
   ErrorData>`: look up `state.owners` — a miss answers
   `ErrorData::invalid_params("unknown task: {task_id}", None)` (rmcp's
   `unknown_task` shape, `-32602`). Fail closed with the same `-32602`
   ONLY when `recorded.planned` is true and `security.plan_for(route_id)`
   no longer resolves. Otherwise re-run `kernel_authn(security,
   route_id, headers)` and require outcome equality with the record:
   `principal_tag: None` matches only `KernelAuthn::Public` (a plan-less
   or public plan route — `kernel_authn` already answers `Public` for
   both); `Some(tag)` matches only `Granted(p)` with
   `format!("{provider_id}:{subject}") == tag`. Any other combination
   answers the same `-32602`.
3. On success: `get_task` →
   `Ok(GetTaskResult::new(state.manager.get_task(task_id)?))`
   (constructor stamps `resultType: "complete"`); `update_task` →
   `state.manager.update_task(task_id, params.input_responses)` (empty
   ack; unknown keys ignored per the document); `cancel_task` →
   `state.manager.cancel_task(task_id)` (empty ack; the runner settles the
   status). NEVER remove the owner entry on a terminal transition — the
   task must stay owner-readable through the manager's retention window.
   Bounded map: at the start of each `tasks/*` call, drain stale entries
   with `state.owners.retain(|id, _| state.manager.get_task(id).is_ok())`
   (the manager evicts post-retention entries; a missed lookup above also
   removes nothing — `retain` covers abandoned terminal tasks).
4. In-module `#[cfg(test)]` tests driving `TasksState` + a stub
   `McpBindSecurity` directly (no HTTP).

**Tests:**
- `owner_mismatch_answers_unknown_task` — setup: task owned by
  principal tag "prov:alice"; action: verify with tag "prov:bob"; assert
  the `-32602` invalid-params error.
- `planned_vanished_fails_closed` — setup: owner record with
  `planned: true` whose route id has no plan in the security book; action:
  verify; assert `-32602`.
- `never_planned_public_route_matches_public_only` — setup: owner record
  with `planned: false`, `principal_tag: None` on a plan-less route;
  action: verify with `Public`; assert ok; verify with `Granted`; assert
  `-32602`.
- `cancel_on_terminal_leaves_status` — setup: task settled `completed`
  in the manager; action: `cancel_task`; assert ok ack and
  `tasks/get` still reports `completed` (owner entry still present).
- `owner_map_drains_evicted_entries` — setup: two owner records, one
  whose manager entry was evicted; action: run the drain; assert only the
  live entry remains.
- command: `cargo test -p camel-component-mcp --lib`
- expected: fail before (no overrides), pass after.

**Acceptance:**
- `cargo test -p camel-component-mcp --lib` passes.
- `cargo clippy -p camel-component-mcp -- -D warnings` exits 0.

- [x] 1.4

## camel-component-mcp / wire tests

### Task 1.5: Gate + advertisement wire tests

**Files:**
- `crates/components/camel-component-mcp/tests/tasks_extension_test.rs` (new)

**Steps:**
1. Build the harness: `next_bind()` (unique loopback IPs — this file owns
   `127.0.0.98` onward, stated in the header comment; the registry is
   process-global and other test files own 81–97 and lower ranges),
   `server_config(bind, tasks: Option<serde_json::Value>)`
   (merge the tasks block into the JSON config), `spawn_with_tasks`, and a
   raw POST helper carrying headers `MCP-Protocol-Version: 2026-07-28` and
   `Mcp-Method: <method>` (the SEP-2243 convention the skills tests use,
   see `tests/skills_extension_test.rs`) and
   body `_meta` = `{"io.modelcontextprotocol/protocolVersion":
   "2026-07-28", "io.modelcontextprotocol/clientCapabilities":
   {"extensions": {"io.modelcontextprotocol/tasks": {}}}}` (declaring
   variant) with a flag to omit the extension declaration. Assert on
   JSON-RPC `error.code` (and result fields), never on HTTP status codes.
   Every route `rx.recv()` and every spawned join await is bounded by
   `tokio::time::timeout` — never awaited bare. Register the
   tool route with the mpsc-receiver pattern from
   `tests/server_tool_dispatch_test.rs` (`register_tool` helper: real
   registry sender into the spawned listener's tool registry, ready via
   the same readiness call the existing tests use); `tools/call`
   arguments are `{"id": "<value>"}` per the `id_schema` fixture.
2. Write the tests below (raw JSON asserts on the discover reply and JSON-
   RPC error codes).

**Tests:**
- `tasks_extension_not_advertised_without_config` — setup: listener
  without a tasks block, one registered tool; action: POST
  `server/discover`, then `tasks/get`, `tasks/update`, and `tasks/cancel`
  with `{"taskId": "x"}`; assert the capabilities still carry the Tools
  and Resources entries and no
  `io.modelcontextprotocol/tasks` entry, and all three methods answer error
  code `-32601` (method not found); also POST a declaring `tools/call` and
  assert the reply result has no `resultType: "task"` (final
  `CallToolResult`, requirement 1 pin).
- `tasks_extension_advertised_with_config` — setup: listener with
  `tasks: {"tools": ["slow-export"]}` and the tool registered; action:
  POST `server/discover`; assert
  `capabilities.extensions["io.modelcontextprotocol/tasks"]` is present
  and `{}`.
- command: `cargo test -p camel-component-mcp --test tasks_extension_test`
- expected: fail before (no advertisement logic), pass after 1.1–1.4.

**Acceptance:**
- Both tests pass; `RAW_IO_TIMEOUT`-style bounds (5 s) on every raw
  exchange; no bare `tokio::time::sleep` (lint-test-sleep).

- [x] 1.5

### Task 1.6: Lifecycle wire tests (create, poll, complete, fail, expire)

**Files:**
- `crates/components/camel-component-mcp/tests/tasks_extension_test.rs` (modified)

**Steps:**
1. Add a controllable tool fixture: the registered route's mpsc receiver is
   owned by the test; replies are sent by explicitly calling
   `invocation.reply.send(McpToolResult { … })`, so completion timing is
   test-controlled (no sleeps).
2. Write the tests below. Waiting on status transitions uses a bounded
   poll loop over `tasks/get` (per-attempt `RAW_IO_TIMEOUT`, overall
   deadline 5 s), never `sleep`.

**Tests:**
- `long_running_tool_dispatch_creates_a_task` — setup: gated listener,
  allowlisted `slow-export`, test holds the route; action: declaring
  `tools/call`; assert the reply result carries `resultType: "task"`, a
  non-empty `taskId`, `status: "working"`, numeric `ttlMs` >
  0, numeric `pollIntervalMs`, ISO-8601 `createdAt`/`lastUpdatedAt`; also
  register a non-allowlisted sibling tool `quick-add` and send a declaring
  `tools/call` to it — assert its reply is the final `CallToolResult` with
  no `resultType: "task"`.
- `task_poll_reports_running_then_complete` — setup: same fixture;
  action: create the task, POST `tasks/get` immediately, release the route
  with `McpToolResult { content: "done", is_error: false }`, poll again;
  assert first poll: `resultType: "complete"`, `status: "working"`, no
  `result` field; second poll: `status: "completed"` with
  `result.content[0].text == "done"` and `result.isError == false`
  (durable creation + `resultType: "complete"` asserted here).
- `task_tool_error_completes_the_task` — release the route with
  `is_error: true`; assert the task is `completed` and
  `result.isError == true` (document: tool errors are NOT `failed`).
- `task_protocol_fault_fails_the_task` — drop the test-side reply sender
  without answering (the runner observes a dropped channel); poll; assert
  `status: "failed"` and `error.code == -32603` with a generic message.
- `task_unknown_id_is_invalid_params` — declaring `tasks/get` with a
  never-issued id; assert error code `-32602`. Also a declaring
  `tasks/update` with the same unknown id → `-32602`.
- `task_update_acks_empty` — for a live task: declaring `tasks/update`
  with `inputResponses: {"k": {"action": "accept"}}`; assert the ack
  result carries `resultType: "complete"` and no payload keys, and the
  task is still `working` (update is a no-op ack here).
- `task_cancel_unknown_id_is_invalid_params` — declaring `tasks/cancel`
  with a never-issued id; assert error code `-32602`.
- `task_unavailable_bridge_answers_synchronously` — setup: gated
  listener, allowlisted tool registered and ready, then the test drops its
  route receiver (bridge gone); action: declaring `tools/call`; assert the
  reply is the today-shaped unavailable error (JSON-RPC error, not a
  result) and carries no `resultType: "task"` (no task was created).
- `task_outlives_dispatch_timeout` — setup: server config with
  top-level `dispatch_timeout_secs: 1` (it is a server-config key, NOT a
  `tasks` member — `McpTasksConfig` denies unknown fields) and default
  `ttl_ms`; allowlisted route whose delayed reply is produced by a
  module-level non-test `async fn reply_after(invocation, delay, content)`
  spawned with `tokio::spawn(reply_after(..))` and sleeping 1.5 s before
  replying (a sleep inside a spawned non-test async fn is
  lint-legitimate per `lint-test-sleep`: only closures and nested/assoc
  fns are exempt, async blocks in the test body are scanned — so no
  `async move {}` with a sleep inline); action: declaring
  `tools/call`, then poll `tasks/get` (bounded loop, overall deadline 5 s);
  assert the create reply is a task handle (NOT a dispatch-timeout error —
  the dispatch timeout does not bound task mode) and the poll reports
  `completed` with the route result.
- `task_expires_after_ttl` — setup: tasks block with `ttl_ms: 250`; hold
  the route; create; poll past the TTL (bounded loop): first non-working
  poll reports `status: "failed"` with `error.code == -32603`; also assert
  the route-side `invocation.reply.closed()` resolves (TTL released the
  dispatch); continue polling past the retention window (overall deadline
  5 s): a later poll answers error code `-32602`.
- command: `cargo test -p camel-component-mcp --test tasks_extension_test`
- expected: fail before 1.3/1.4, pass after.

**Acceptance:**
- All listed tests pass; no `tokio::time::sleep`/`std::thread::sleep`
  directly in test fn bodies or inline async blocks (sleeps only inside
  spawned non-test async fns — the lint scans async blocks as direct
  body); `cargo xtask lint-test-sleep` count does not increase; every raw
  exchange bounded by timeouts.

- [x] 1.6

### Task 1.7: Cancellation wire test

**Files:**
- `crates/components/camel-component-mcp/tests/tasks_extension_test.rs` (modified)

**Tests:**
- `task_cancel_cancels_the_underlying_dispatch` — setup: gated listener,
  test holds the route (never answers), task created; action: declaring
  `tasks/cancel` for the taskId; assert the ack carries
  `resultType: "complete"` with no payload keys; then assert (a)
  the route-side `invocation.reply.closed()` resolves — the dispatch was
  abandoned (reply receiver dropped → bridge drops `send_and_wait` →
  per-dispatch token cancels; the route-stop-at-step-boundary contract is
  the existing ADR-0043 behavior this seam reuses), (b) a bounded poll of
  `tasks/get` reports `status: "cancelled"`.
- `task_cancel_on_terminal_acks_without_status_change` — release the route
  to `completed` first, then `tasks/cancel`; assert empty ack and
  `tasks/get` still reports `completed`.
- command: `cargo test -p camel-component-mcp --test tasks_extension_test`
- expected: fail before 1.3/1.4, pass after.

**Acceptance:**
- Both tests pass; the test asserts the reply channel closed BEFORE
  asserting the cancelled status (proves the dispatch-release order).

- [x] 1.7

### Task 1.8: Auth, cap, and surface wire tests

**Files:**
- `crates/components/camel-component-mcp/tests/tasks_extension_test.rs` (modified)

**Steps:**
1. Use the auth harness pattern from `tests/server_tool_dispatch_test.rs`
   (kernel-authn seam, `security_policy` plan with
   `{"require": "auth"}` + `ProviderRegistry`/`TokenAuthenticator`
   fixtures) for the caller-identity tests.
2. Write the tests below.

**Tests:**
- `tasks_methods_reject_undeclaring_callers` — setup: gated listener;
  action: POST `tasks/get`, `tasks/update`, `tasks/cancel` WITHOUT the
  tasks extension in `_meta.clientCapabilities` (but with a valid-looking
  id); assert each answers error code `-32021`.
- `task_not_created_for_undeclaring_caller` — setup: gated listener,
  allowlisted tool registered, route held by the test; action: `tools/call`
  WITHOUT the tasks declaration; assert the reply is a normal synchronous
  result with `resultType: "complete"` and NO `taskId` field (a
  non-declaring caller is served synchronously — `-32021` is reserved for
  `tasks/*` methods; the server MUST NOT return a task handle to it).
- `task_creation_follows_catalog_authentication` — setup: allowlisted tool
  on a plan requiring auth; action: declaring `tools/call` with valid
  credentials, then the same call without credentials; assert the first
  reply is a task handle, the second is the denial the synchronous path
  produces (no `resultType: "task"`), and caller A's own `tasks/get` for
  the created id succeeds while the unauthenticated caller's `tasks/get`
  for that id answers `-32602` (no task was created for the denied call).
- `task_foreign_caller_gets_unknown_task` — setup: task created by caller
  A (valid credentials); action: caller B (no credentials, then a second
  principal differing in `Principal.subject`) sends `tasks/get` and
  `tasks/cancel` for that id; assert both answer `-32602`; then caller A's
  `tasks/get` succeeds.
- `task_cap_falls_back_to_synchronous` — setup: tasks block with
  `max_live_tasks: 1`; action: spawn up to 8 concurrent declaring
  `tools/call`s (each POST on its own spawned task, all routes held);
  release all routes; await every join handle (bounded by 5 s); assert
  exactly one reply carries `resultType: "task"` and the other replies are
  synchronous fallbacks whose results carry `resultType: "complete"` (NOT
  a task handle) — the atomic cap never lets concurrency exceed one live
  task; the task-mode reply completes as a task.
- `resource_read_does_not_create_a_task` — setup: gated listener with a
  registered resource (`register_resource` pattern from
  `tests/server_resource_dispatch_test.rs`); action: declaring
  `resources/read`; assert the reply carries the resource content and no
  `resultType: "task"`.
- command: `cargo test -p camel-component-mcp --test tasks_extension_test`
- expected: fail before 1.3/1.4, pass after.

**Acceptance:**
- All listed tests pass; `cargo test -p camel-component-mcp` passes (whole
  crate); `cargo clippy -p camel-component-mcp --all-targets -- -D
  warnings` exits 0.

- [x] 1.8

### Task 1.9: Docs sync (mcp.md, CONTEXT.md, CONTEXT-MAP.md)

**Files:**
- `docs/src/components/mcp.md` (modified)
- `crates/components/camel-component-mcp/CONTEXT.md` (modified)
- `CONTEXT-MAP.md` (modified)

**Steps:**
1. `docs/src/components/mcp.md`: add `tasks` to the shared-listener
   conflict-key list and the config-key list (the lists that mention
   `skills_root`), and add a short "Tasks extension" section: opt-in via
   the `tasks` block (`tools` allowlist, `ttl_ms`, `poll_interval_ms`,
   `max_live_tasks`), creation for allowlisted long-running tools only,
   `tasks/get` polling, `tasks/cancel` mapped onto the dispatch
   cancellation seam, TTL retention, and the cap's synchronous fallback.
   Mirror the skills section's tone and length.
2. Crate `CONTEXT.md`: extend the config-key list and add a Tasks
   paragraph (same content as the docs section, terser).
3. `CONTEXT-MAP.md`: add the Tasks term next to the Skills entry in the
   domain glossary and extend the shared-listener conflict keys.
4. English prose per the language policy; ASD-STE100 style for durable
   prose.

**Tests:**
- No new Rust tests; documentation gates:
  `cargo xtask lint-context-citations` and `cd docs && mdbook test`.
- command: `cargo xtask lint-context-citations && cd docs && mdbook test`
- expected: pass (N/A before — docs land with the feature).

**Acceptance:**
- Both doc gates exit 0; no `rmcp::` mentions in docs prose.

- [x] 1.9
