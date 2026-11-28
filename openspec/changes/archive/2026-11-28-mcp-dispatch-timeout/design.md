# Design: mcp-dispatch-timeout

## Context

`dispatch_bound` (`adapter/server.rs:799`) wraps one dispatch — send the
invocation over an mpsc channel to the consumer bridge, await the one-shot
reply — under `tokio::time::timeout(TOOL_DISPATCH_TIMEOUT, …)`, a constant.
On expiry the adapter answers the client a structured `internal_error` and
drops its `reply_rx`. The bridge task (`consumer.rs:526 spawn_tool_bridge`,
`:615 spawn_resource_bridge`) however keeps `ctx.send_and_wait(exchange)`
awaiting to completion: nothing on the route side observes the expiry, so
the route keeps working after the caller gave up.

rc-29t24 landed the dispatch-cancellation contract
(`camel-api/src/exchange.rs`: `Exchange::begin_dispatch_cancel` stamps the
`CamelDispatchCancel` marker; `ConsumerContext::send_and_wait`
(`camel-component-api/src/consumer.rs:446`) disarms it on a completed reply
and — critically — **dropping the returned future before the reply cancels
the dispatch token**; the pipeline observes the cancellation at the next
step boundary, so the in-flight step finishes and later steps do not run. On
shutdown (the consumer-lifetime token already cancelled) the drop is
shutdown-driven: the dispatch signal is not cancelled and the ADR-0043 drain
grace governs the exchange. The `direct:` caller-timeout path already
cancels this way. The MCP bridge never drops the future — that is the whole
defect.

## Decision

**Expiry stays owned by the adapter (one timer); the bridge reacts to the
adapter's stop by dropping its `send_and_wait` future.**

- `McpServerConfig` gains `dispatch_timeout_secs: u64`
  (`#[serde(default = "default_dispatch_timeout_secs",
  deserialize_with = "deserialize_dispatch_timeout_secs")]`), default 10,
  integer ≥ 1, rejection messages in the `request_timeout_secs` style.
  `DEFAULT_DISPATCH_TIMEOUT_SECS: u64 = 10` lives in `config.rs` (single
  source, consumed by the serde default; the adapter receives the
  configured duration threaded through `mcp_router` from the registry).
- `McpServerAdapter` gains a `dispatch_timeout: Duration` field;
  `dispatch_bound` takes the duration as a parameter. `mcp_router` threads
  it from `registry.rs` (both spawn sites: the TLS branch at `:540`, the
  plain branch at `:579`).
- In both bridge tasks the inner per-invocation task selects:

  ```rust
  tokio::select! {
      result = ctx.send_and_wait(exchange) => { /* unchanged reply path */ }
      _ = invocation.reply.closed() => {
          // Adapter gave up (the dispatch timeout expired): nobody will read
          // the reply. Dropping this future cancels the dispatch; the pipeline
          // stops at its next step boundary — the same contract a `direct:`
          // caller timeout follows.
      }
  }
  ```

  Rejected alternative: a second timer in the bridge. It duplicates the
  configured duration on the consumer side (config does not reach
  `spawn_tool_bridge` today), lets two timers disagree, and invents a
  second mechanism where the rc-29t24 drop-driven contract already exists.
- Rejected alternative: a per-route bound (a `timeout_ms` URI option, as
  `direct:` has). It needs DSL lowering, macro-derived URI metadata, a
  regenerated route schema, and DSL docs — out of proportion for one
  observer finding. The adapter is per-bind, so the bind is the only scope
  it can apply without new plumbing; a per-route override can tighten it
  later.
- `closed()` (not `is_closed()`) is deliberate: it fires exactly when the
  adapter drops its reply receiver, and nobody reads the reply after that.
  Today the adapter drops it when the bound expires (or once the route
  replied, after the select completed). A client disconnect does NOT drop
  it: rmcp 3.9.0 runs each request handler in a detached task and drains
  rather than aborts in-flight handlers on cancellation (`serve_inner` in
  its `src/service.rs`), and the adapter never reads rmcp's per-request
  token — a disconnected client's dispatch is therefore cancelled at bound
  expiry, not at the disconnect. Observing that token is a follow-up, out
  of scope. The `closed()` branch sends nothing (the receiver is gone) and
  skips the reply/failure projection.
- The timeout error shape is unchanged: `internal_error`, "`{label} route
  did not reply within the dispatch timeout`". No new error code.

## Rationale (moves into the spec)

10 s matches the repo's consumer-side await-bound order of magnitude
(`camel-mqtt`'s 10-second join timeout). It is shorter than the `direct:`
default dispatch timeout (30 s) because an MCP host polls a tool with its
own client-side timeout and expects a prompt structured answer; a route
slower than the bound is cancelled at its next step boundary instead of
answering into a dropped reply channel.

## Affected crates / boundaries

`camel-component-mcp` plus `camel-test` (real-route test only; no
camel-api/camel-core change — the cancel token rides the existing Exchange
extension). Touch points:

- `config.rs` — serde surface, `DEFAULT_DISPATCH_TIMEOUT_SECS`, unit tests
  (every `McpServerConfig` construction stays `serde_json`-based).
- `adapter/server.rs` — adapter field, `dispatch_bound` parameter, both
  `dispatch_bound` call sites.
- `registry.rs` — thread the duration into both `mcp_router` calls, and
  `check_conflict` gains the new key: two server configs sharing a bind
  MUST NOT declare different `dispatch_timeout_secs` (the adapter is
  per-bind; a differing value would be ambiguous). Rejection message:
  `conflicting bind '{bind}': dispatch_timeout_secs differs from the
  existing shared listener`, consistent with the existing conflict
  messages.
- `consumer.rs` — bridge select in `spawn_tool_bridge` and
  `spawn_resource_bridge`.
- Every config construction goes through `serde_json::from_value(json!({…}))`, so the serde default covers them all — no struct literal exists (`grep -rn 'McpServerConfig {' crates | grep -vE 'fn |struct |impl '` returns only signatures). The unit-test `test_adapter` literal (`server.rs:1343`) gains the new adapter field.
- Docs: CONTEXT-MAP.md "Shared Listener" entry, the component
  `CONTEXT.md` `mcp.servers.<name>` key list, and the user guide
  `docs/src/components/mcp.md` (shared-listener conflict list and
  `Configuration` key list) gain the new key plus a short paragraph.
- Tests: `config.rs` unit tests + new
  `crates/components/camel-component-mcp/tests/server_dispatch_timeout_test.rs`
  (hand-owned-channel pattern, observes the envelope's cloned
  dispatch-cancel token directly) + new
  `crates/camel-test/tests/mcp_dispatch_timeout_test.rs` (real two-step
  route via `CamelTestContext`, following `mcp_server_auth_test.rs`
  setup) + a resource-bridge variant of the token test (same mcp-crate
  file) + a registry conflict test. `camel-test` lane:
  `cargo test -p camel-test --features integration-tests --no-run` plus a
  run of the new test.

## Test notes (reproduce-first)

Token observability: in a real route the pipeline takes the marker at
entry, so steps never see it — the mcp-crate test observes the token via
the dispatched exchange's envelope (test-owned channel, hand-owned-channel
pattern from `server_consumer_e2e_test.rs`). The stalled tests keep the
received envelope alive on the test's stack — `reply_tx` neither sent nor
dropped — because a dropped `reply_tx` completes `send_and_wait` with
`ChannelClosed` before `disarm()`, which cancels the token through the drop
guard and answers the client with the generic `isError` body (a false pass
before the fix).

"Later steps do not run" needs a real pipeline (the step-boundary check
lives in camel-core), so that scenario runs in
`crates/camel-test/tests/mcp_dispatch_timeout_test.rs` with a real
two-step route: a first step gated on a test signal and a counting second
step. No wall-clock sleeps: tests either await a test signal or the
cancel token itself, inside explicit wait bounds — `lint-test-sleep`
clean.

Before the fix,
`expired_dispatch_does_not_run_later_steps`,
`expired_dispatch_cancels_the_route_exchange`, and its resource-bridge
variant `expired_resource_dispatch_cancels_the_route_exchange` fail: the
bridge runs the route to completion after the client's timeout error. After
the fix the token cancels and the later step never runs. Failing-first
output is recorded in the mission park.
