# Tasks: mcp-dispatch-timeout

## camel-component-mcp config

### Task 1.1: Config surface — `dispatch_timeout_secs` on `McpServerConfig`

**Files:**
- `crates/components/camel-component-mcp/src/config.rs` (modified)

**Steps:**
1. In `config.rs`, add `pub(crate) const DEFAULT_DISPATCH_TIMEOUT_SECS: u64 = 10;` next to the existing `default_request_timeout_secs`, with the doc comment carrying the rationale that moves into the spec (10 s = consumer-side await-bound order of magnitude, shorter than the `direct:` 30 s default because MCP hosts poll with their own client-side timeout).
2. Add `fn default_dispatch_timeout_secs() -> u64 { DEFAULT_DISPATCH_TIMEOUT_SECS }` and `fn deserialize_dispatch_timeout_secs<'de, D>(deserializer: D) -> Result<u64, D::Error>` mirroring `deserialize_request_timeout_secs` (`config.rs:22-45`) byte-for-byte in message style: non-integer → `dispatch_timeout_secs must be an integer number of seconds of at least 1`; below minimum → `dispatch_timeout_secs must be at least 1 (got N)` with N interpolated as the offending value.
3. Add the field to `McpServerConfig` after `skills_root` (config.rs:320): `#[serde(default = "default_dispatch_timeout_secs", deserialize_with = "deserialize_dispatch_timeout_secs")] pub dispatch_timeout_secs: u64`, doc comment in the `skills_root` style (what it bounds, default, minimum). Also add `dispatch_timeout_secs` to the TOML-only key list in the `merge_declared_server` doc comment (`src/consumer.rs:67`, today `(`allowed_hosts`, `security_policy`)`): the key has no DSL counterpart and rides the TOML config through the merge untouched.
4. Verify zero struct literals need fixing: `grep -rn 'McpServerConfig {' crates | grep -vE 'fn |struct |impl '` must return only function signatures — every config construction in the repo goes through `serde_json::from_value(json!({...}))`, so the serde default covers them all; do not touch the `json!` constructions. Confirm with `cargo check -p camel-component-mcp -p camel-test --all-targets`.
5. Add the unit tests below in `config.rs`'s existing `#[cfg(test)] mod tests`, following the `request_timeout_secs` test style at `config.rs:711-750`.

**Tests:** (executable spec — name, arrange, act, assert)
- `dispatch_timeout_defaults_to_ten_seconds`: deserialize `{"bind": "127.0.0.1:9100"}` as `McpServerConfig` → assert `cfg.dispatch_timeout_secs == 10`. Command: `cargo test -p camel-component-mcp --lib dispatch_timeout_defaults_to_ten_seconds`. Expected before impl: compile error (no field).
- `dispatch_timeout_rejects_zero_and_negative`: deserialize `{"bind": "...", "dispatch_timeout_secs": 0}` → assert error message contains `dispatch_timeout_secs must be at least 1 (got 0)`; deserialize with `-1` → assert error message contains `dispatch_timeout_secs must be an integer number of seconds of at least 1`. Command: `cargo test -p camel-component-mcp --lib dispatch_timeout_rejects_zero_and_negative`. Expected before impl: compile error.

**Acceptance:**
- `cargo test -p camel-component-mcp --lib` passes.
- `cargo check -p camel-component-mcp -p camel-test --all-targets` exits 0.
- `cargo fmt --check -p camel-component-mcp` and `cargo clippy -p camel-component-mcp --all-targets -- -D warnings` exit 0.

- [x] 1.1

## camel-component-mcp adapter + registry

### Task 1.2: Thread the configured bound through adapter and registry; reject conflicting shared-bind values

**Files:**
- `crates/components/camel-component-mcp/src/adapter/server.rs` (modified)
- `crates/components/camel-component-mcp/src/registry.rs` (modified)
- `crates/components/camel-component-mcp/tests/server_registry_test.rs` (modified)

**Steps:**
1. In `server.rs`, add field `dispatch_timeout: Duration` to `McpServerAdapter` (after `skills`, server.rs:134), doc comment: per-bind bound applied by `dispatch_bound`, from `McpServerConfig::dispatch_timeout_secs`.
2. `dispatch_bound` (server.rs:799) gains a `timeout: Duration` parameter and uses it instead of the constant `TOOL_DISPATCH_TIMEOUT`; delete the constant — `grep -rn TOOL_DISPATCH_TIMEOUT crates` lists exactly three lines: its definition (server.rs:101), the `dispatch_bound` doc link (:792), and the call site (:806). Update the doc comment on `dispatch_bound`: replace the `[`TOOL_DISPATCH_TIMEOUT`]` link with "the bind's configured dispatch timeout", and replace the clause `a route slower than the bound answers into a dropped reply channel so the caller gets a timeout error` with `a route slower than the bound gets a timeout error; the consumer bridge then cancels the route exchange (rc-29t24 drop contract)`.
3. Update both `dispatch_bound` call sites (`server.rs:252` tool dispatch, `server.rs:375` resource dispatch) to pass `self.dispatch_timeout`.
4. In `mcp_router` (server.rs:987) add parameter `dispatch_timeout: Duration`, set it on the `McpServerAdapter` literal (server.rs:996), update the doc comment listing the router's inputs. The function then has 8 parameters — past clippy's `too_many_arguments` threshold (7), an error under `-D warnings` — so add `#[allow(clippy::too_many_arguments)] // flat parameter list mirrors the listener's config surface` directly above `pub(crate) fn mcp_router(` (repo precedent: `crates/camel-config/src/config.rs:1147`). Also update the unit-test `test_adapter` literal (server.rs:1343) with `dispatch_timeout: Duration::from_secs(crate::config::DEFAULT_DISPATCH_TIMEOUT_SECS)`.
5. In `registry.rs`, add `use std::time::Duration;` after `use std::sync::{Arc, Mutex, OnceLock, Weak};` (the file names `Duration` only fully qualified today) and pass `Duration::from_secs(cfg.dispatch_timeout_secs)` as the last argument at both `mcp_router` call sites (registry.rs:540 TLS branch, :579 plain branch); `cfg` is the bind's `McpServerConfig` at both sites — the same `cfg` that supplies `cfg.allowed_hosts.clone()`.
6. In `check_conflict` (registry.rs:451-480), add a `dispatch_timeout_secs` comparison alongside the existing per-key checks, emitting `conflicting bind '{bind}': dispatch_timeout_secs differs from the existing shared listener`, mirroring the existing messages' exact style (read them first).
7. Add the conflict test below to `tests/server_registry_test.rs`, following `conflicting_bind_max_tools_rejected` (server_registry_test.rs:273-295): `let mut five = cfg(bind, None); five.dispatch_timeout_secs = 5;` goes through `McpServerRegistry::global().get_or_spawn(bind, &five).await.unwrap()`; then `let mut ten = five.clone(); ten.dispatch_timeout_secs = 10;` goes through a second `get_or_spawn` whose `Err` the test asserts. Bind `"127.0.0.30:0"` — unused in that file (the global registry is keyed by the bind string).

**Tests:** (executable spec — name, arrange, act, assert)
- `conflicting_dispatch_timeout_on_a_shared_bind_is_rejected`: as step 7 → assert `matches!(err, McpError::Endpoint(ref message) if message.contains("conflicting bind '") && message.contains("dispatch_timeout_secs differs from the existing shared listener"))`. Command: `cargo test -p camel-component-mcp --test server_registry_test conflicting_dispatch_timeout_on_a_shared_bind_is_rejected`. Expected before impl: fails (no conflict detected).
- Regression: extend the existing same-value test `second_consumer_reuses_listener` (server_registry_test.rs:104-120) with the new key — `let mut cfg = cfg(bind, None); cfg.dispatch_timeout_secs = 5;` feeds both lookups — and keep its asserts (same `local_addr`, `spawn_count == 1`). Command: `cargo test -p camel-component-mcp --test server_registry_test second_consumer_reuses_listener`. Expected before impl: compile error (no field).

**Acceptance:**
- `cargo test -p camel-component-mcp` passes (full crate suite).
- `cargo fmt --check -p camel-component-mcp` and `cargo clippy -p camel-component-mcp --all-targets -- -D warnings` exit 0.
- `grep -rn TOOL_DISPATCH_TIMEOUT crates/components/camel-component-mcp` prints nothing (definition, doc link, and call site all removed).

- [x] 1.2

## Behavioral tests (reproduce-first — author and record failures BEFORE the bridge fix)

### Task 1.3: Dispatch-timeout behavioral tests, failing-first evidence

**Files:**
- `crates/components/camel-component-mcp/tests/server_dispatch_timeout_test.rs` (new)
- `crates/camel-test/tests/mcp_dispatch_timeout_test.rs` (new)

**Steps:**
1. Author `tests/server_dispatch_timeout_test.rs` in the `server_consumer_e2e_test.rs` hand-owned-channel pattern (real `McpServerRegistry::get_or_spawn` listener + `McpComponent` consumer; the test owns the route channel and acts as the pipeline). Copy that file's private helpers (`rt`, `server_cfg`, `component_with_server`, `consumer_for`, `test_context`, `rmcp_client`, `encoded`, `id_schema`; server_consumer_e2e_test.rs:45-113) and add the key to the server-config JSON: `"dispatch_timeout_secs": 1` for the expiry tests, `"dispatch_timeout_secs": 5` for the inside-the-bound test. Token observation: `ConsumerContext::send_and_wait` stamps the dispatch-cancel marker on the exchange before sending it (`crates/components/camel-component-api/src/consumer.rs:446-457`), and no real pipeline runs in this pattern — the test channel receives the envelope, so the marker is still present: `let token = envelope.exchange.dispatch_cancel().expect("dispatch marker present")` clones it.
   Hold discipline for the three stalled tests: the test body itself receives the envelope (`timeout(Duration::from_secs(2), route_rx.recv())`) and keeps that binding alive until its last assertion — `reply_tx` is neither sent nor dropped. A dropped `reply_tx` completes `send_and_wait` with `ChannelClosed` before `disarm()` (camel-component-api/src/consumer.rs:460-461), which cancels the token through the drop guard and answers the client with the generic `isError` body — a false pass before the fix. The client call therefore runs in a spawned task (`let call = tokio::spawn(async move { peer.call_tool(params).await });`), awaited as `timeout(Duration::from_secs(5), call)`. Binds, distinct strings for the global registry: `127.0.0.81:0` (tool cancel), `127.0.0.82:0` (resource cancel), `127.0.0.83:0` (unchanged), `127.0.0.84:0` (read-from-config).
2. Author the four mcp-crate tests (specs below).
3. Author `crates/camel-test/tests/mcp_dispatch_timeout_test.rs`. Harness: copy the private helpers of `crates/camel-test/tests/mcp_server_auth_test.rs:47-179` (`RawJsonRpc`, `encoded`, `id_schema`, `server_cfg`, `component_with_server`, `raw_json_rpc_post`, `tools_call`), bounding the copied `read_to_end` with `tokio::time::timeout(Duration::from_secs(10), …)`; build the context as `build_secure_mcp_route_with_sources` does (:193-236) minus the security fixture — `#[tokio::test(flavor = "multi_thread")]`, `CamelTestContext::builder().with_component(component).with_mock().build()`, `h.add_route(route).await`, `h.start().await`, then `McpServerRegistry::global().get_or_spawn(bind, &cfg)`. No `with_time_control()`: the bound is the adapter's real 1 s timer in another task. Server config `"dispatch_timeout_secs": 1`, bind `"127.0.0.85:0"`. Route: `RouteBuilder::from("mcp:crm/tool/lookup?schema={encoded id_schema}")` with two `.process(move |ex: Exchange| { … async move { …; Ok(ex) } })` steps and `.to("mock:done")`, the gated-step shape of `abandoned_dispatch_stops_before_the_next_step` (`crates/camel-test/tests/direct_concurrent_admission_test.rs:338-374`): step 1 does `entered.fetch_add(1, Ordering::SeqCst)` then awaits `gate.notified()` (`tokio::sync::Notify`); step 2 does `later.fetch_add(1, Ordering::SeqCst)` then `later_ran.notify_one()` (`entered` and `later` are `Arc<AtomicUsize>`, `later_ran` a second `Notify`).
4. Run the five tests. Record full output to `/home/shared/tmp/mcp-dispatch-timeout/failing-first.txt` (`mkdir -p /home/shared/tmp/mcp-dispatch-timeout` first): the three cancellation tests (`expired_dispatch_cancels_the_route_exchange`, `expired_resource_dispatch_cancels_the_route_exchange`, `expired_dispatch_does_not_run_later_steps`) MUST FAIL (token never cancels / counter increments — the route runs to completion after the client's timeout error, today's defect); the other two MUST PASS. DO NOT FIX anything in `src/` in this task — this task only authors tests and records evidence. If a test fails differently than its `expected` line says, STOP and report `test-design-gap: <what>` instead of adjusting the test to pass.

**Tests:** (executable spec — name, arrange, act, assert)
- `expired_dispatch_cancels_the_route_exchange` (mcp crate): server `dispatch_timeout_secs = 1`, tool consumer `mcp:crm/tool/lookup?schema=…`, stalled shape from step 1 → the spawned `call_tool` resolves `Err` within 5 s and `error.to_string()` contains `route did not reply within the dispatch timeout` (error-assert precedent: `server_resource_dispatch_test.rs:261-276`) → assert `tokio::time::timeout(Duration::from_secs(5), token.cancelled()).await` is `Ok(())` (context string `"the dispatch must cancel once the adapter gave up"`). Command: `cargo test -p camel-component-mcp --test server_dispatch_timeout_test expired_dispatch_cancels_the_route_exchange`. Expected before Task 1.4: FAIL — the 5 s `token.cancelled()` bound elapses.
- `expired_resource_dispatch_cancels_the_route_exchange` (mcp crate): same shape through a resource consumer, `mcp:crm/resource/customers?uri=crm://customers` (e2e precedent server_consumer_e2e_test.rs:136-152) → the spawned `peer.read_resource(ReadResourceRequestParams::new("crm://customers"))` resolves `Err` within 5 s naming `resource 'crm://customers' route did not reply within the dispatch timeout` → assert the cloned token is cancelled within the 5 s bound. Command: `cargo test -p camel-component-mcp --test server_dispatch_timeout_test expired_resource_dispatch_cancels_the_route_exchange`. Expected before Task 1.4: FAIL — the 5 s `token.cancelled()` bound elapses.
- `route_answering_inside_the_bound_is_unchanged` (mcp crate): server `dispatch_timeout_secs = 5`, e2e shape verbatim (spawned route task replies `Ok(out)` over `envelope.reply_tx`, client awaited inline) → client receives the route's answer → assert the cloned token is NOT cancelled after the reply: drain by driving one further bounded client round-trip (`tools/list` via the existing `timeout_wait` helper, `camel-component-api/src/test_support.rs:306`), then assert `!token.is_cancelled()` (context string `"a route answering inside the bound must not be cancelled"`). Command: `cargo test -p camel-component-mcp --test server_dispatch_timeout_test route_answering_inside_the_bound_is_unchanged`. Expected: PASS before and after the bridge fix.
- `dispatch_timeout_is_read_from_config` (mcp crate): server `dispatch_timeout_secs = 1`, stalled shape from step 1 → the spawned `call_tool` resolves `Err` within the 5 s bound (well below the 10 s default) with the timeout message → assert the bound did not elapse (context string `"the configured 1 s bound, not the 10 s default, must drive the expiry"`). Command: `cargo test -p camel-component-mcp --test server_dispatch_timeout_test dispatch_timeout_is_read_from_config`. Expected: PASS (after Task 1.2 the adapter already honors the configured bound).
- `expired_dispatch_does_not_run_later_steps` (camel-test): route and harness as in step 3 → `raw_json_rpc_post(addr, &tools_call("lookup", json!({"id": "42"})), &[("Mcp-Method", "tools/call"), ("Mcp-Name", "lookup")])` → assert `response.value["error"]["code"] == -32603` and its `message` contains `route did not reply within the dispatch timeout` (arrives at ≈1 s) → assert `entered.load() == 1` (the exchange is inside step 1) → `gate.notify_one()` → assert `later.load() == 0` and `tokio::time::timeout(Duration::from_secs(2), later_ran.notified()).await.is_err()` (context string `"the later step ran after the caller gave up"`), then `h.mock().get_endpoint("done").expect("mock endpoint must exist").assert_exchange_count(0).await`. Command: `cargo test -p camel-test --features integration-tests --test mcp_dispatch_timeout_test expired_dispatch_does_not_run_later_steps`. Expected before Task 1.4: FAIL — the 2 s wait resolves (`notify_one` leaves a permit) and `later` is 1: the route ran to completion.
- No `sleep` calls: gates and waits use channels/`token.cancelled()` inside explicit `tokio::time::timeout` bounds (`lint-test-sleep` clean).

**Acceptance:**
- All three cancellation tests fail with the recorded defect evidence in `/home/shared/tmp/mcp-dispatch-timeout/failing-first.txt`; the other two tests pass.
- `cargo fmt --check -p camel-component-mcp -p camel-test` exits 0.
- `cargo clippy -p camel-component-mcp --all-targets -- -D warnings` and `cargo clippy -p camel-test --all-targets -- -D warnings` exit 0.
- `camel-test` lane (AGENTS.md `## COMPONENT LANES`): `cargo test -p camel-test --features integration-tests --no-run` exits 0.
- `cargo xtask lint-test-sleep` and `cargo xtask lint-unbounded-wait` exit 0 — the unbounded-wait ceiling is 0: every `recv`/JoinHandle wait in the two new files sits inside `tokio::time::timeout`, or carries `// allow-test-wait: <reason>`.

- [x] 1.3

## camel-component-mcp consumer bridge

### Task 1.4: Bridge drops `send_and_wait` when the adapter stops waiting — expiry cancels the route

**Files:**
- `crates/components/camel-component-mcp/src/consumer.rs` (modified)

**Steps:**
1. In `spawn_tool_bridge`, change the binding to `let Some(mut invocation) = invocation else { break };` (consumer.rs:535) — `mut` because `oneshot::Sender::closed` takes `&mut self`. In the per-invocation task keep the `if ctx.is_cancelled() { Err(CamelError::ConsumerStopping) }` guard and the message/exchange construction (consumer.rs:547-561) exactly where they are; only `ctx.send_and_wait(exchange).await` (consumer.rs:563) becomes:
   ```rust
   tokio::select! {
       result = ctx.send_and_wait(exchange) => result,
       _ = invocation.reply.closed() => {
           tracing::warn!(
               tool = %invocation.name,
               "tool dispatch abandoned by the adapter: dispatch timeout expired"
           );
           return;
       }
   }
   ```
   The abandonment arm `return`s from the per-invocation task: it sends no reply (the receiver is gone), skips the result/failure projection and the `invocation.reply.send(...)` call, and logs that one `tracing::warn!`. Cancellation of the route exchange happens through the rc-29t24 drop contract when the select drops the `send_and_wait` future — not by anything the arm does. `tokio::select!` drops the branch futures before it runs a handler, so the result arm and the code after it (projection, `reply.send`) stay unchanged.
2. Apply the identical shape to `spawn_resource_bridge`: `let Some(mut read) = read else { break };` (consumer.rs:624), guard and construction untouched, the select replacing only `ctx.send_and_wait(exchange).await` (consumer.rs:647). The abandonment warn logs the redacted URI exactly like the adjacent resource WARNs — `uri = %camel_api::redact::redact_url_fail_closed(&read.uri)`, never the raw `read.uri` (`lint-log-redaction`) — with message `resource read abandoned by the adapter: dispatch timeout expired`.
3. Verify the reproduction flips: re-run the three cancellation tests from Task 1.3 and append the passing output to `/home/shared/tmp/mcp-dispatch-timeout/failing-first.txt` under a `=== after fix ===` header.

**Tests:** (executable spec — name, arrange, act, assert)
- Re-run `expired_dispatch_cancels_the_route_exchange`, `expired_resource_dispatch_cancels_the_route_exchange`, and `expired_dispatch_does_not_run_later_steps` with the exact Task 1.3 commands → all now PASS. Expected: green; the recorded before/after pair is the mission's failing-first evidence.
- Re-run the full mcp crate suite: `cargo test -p camel-component-mcp` → all green (the unchanged-route and read-from-config tests are the regression guards).

**Acceptance:**
- `cargo test -p camel-component-mcp` passes; the three cancellation tests pass.
- `cargo fmt --check -p camel-component-mcp` and `cargo clippy -p camel-component-mcp --all-targets -- -D warnings` exit 0.
- `cargo xtask lint-cancel-tokens` exits 0.

- [x] 1.4

## Docs

### Task 1.5: Document the key where shared-listener keys are listed

**Files:**
- `CONTEXT-MAP.md` (modified)
- `crates/components/camel-component-mcp/CONTEXT.md` (modified)
- `docs/src/components/mcp.md` (modified)

**Steps:**
1. In `CONTEXT-MAP.md`, find the "Shared Listener" entry and add `dispatch_timeout_secs` to its key/conflict list in the entry's existing style.
2. In `crates/components/camel-component-mcp/CONTEXT.md`, find the `mcp.servers.<name>` key list and add the key plus a short paragraph (2-4 sentences) in the adjacent `request_timeout_secs` paragraph's style: what it bounds (one dispatch: send + reply await, tools and resources), default 10 s / minimum 1, the rationale from the spec, and that expiry answers the client with the timeout error and cancels the route exchange at the next step boundary (rc-29t24 contract). Cite by path and symbol, never a bare `file.rs:NN` reference (`lint-context-citations` Rule C). ASD-STE100: short sentences, active voice.
3. In `docs/src/components/mcp.md` (the user guide — `skills_root` and `request_timeout_secs` are both documented there): add `dispatch_timeout_secs` to the shared-listener conflict list in `## Server (Consumer)` (today "(`tls`, `allowed_hosts`, `skills_root`, catalog caps)") and to the `Configuration` key list, and add one paragraph under `## Server (Consumer)` carrying the same content as the `CONTEXT.md` paragraph.
4. `cargo xtask lint-context-citations` must pass — paths and symbols cited in the CONTEXT files resolve. (`lint-single-source` scans `UriOption::new` in component `src/`; it does not read docs and is not part of this task.)

**Tests:** (executable spec — name, arrange, act, assert)
- No new runtime tests. Commands: `cargo xtask lint-context-citations` and `cd docs && mdbook test`. Expected: both exit 0 — the `doc-guide-test` gate applies because `docs/**` changed.

**Acceptance:**
- Both commands exit 0; `docs` unchanged elsewhere (git diff limited to `CONTEXT-MAP.md`, the crate `CONTEXT.md`, and `docs/src/components/mcp.md`).

- [x] 1.5
