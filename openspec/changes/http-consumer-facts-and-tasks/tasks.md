# Tasks: http-consumer-facts-and-tasks

## Task 1.1: Inbound `camel*` header filter and consumer fact precedence (#29)

### Files

- `crates/components/camel-http/src/header_policy.rs` (modified)
- `crates/components/camel-http/src/lib.rs` (modified)
- `crates/components/camel-http/src/lib_tests.rs` (modified)
- `crates/components/camel-http/CONTEXT.md` (modified)
- `docs/adr/0057-http-header-emission-policy.md` (modified)

### Steps

1. Add a stub `pub(crate) fn is_camel_namespace(name: &str) -> bool` to
   `header_policy.rs` that returns `false`, so tests compile before the
   fix.
2. In `lib.rs`, extract the exchange-header construction from the
   consumer loop into a crate-private helper:

   ```rust
   fn fill_request_message(
       msg: &mut Message,
       headers: &http::HeaderMap,
       method: &str,
       path: &str,
       query: &str,
       path_params: &std::collections::HashMap<String, String>,
   )
   ```

   For the red baseline, preserve today's behavior exactly: set
   `CamelHttpMethod`, `CamelHttpPath`, `CamelHttpQuery`, then the
   `path_param_headers(path_params)` entries, then copy every client
   header via `title_case_header` and `Message::set_header` for every
   value where `v.to_str()` is `Ok`. Call the helper from the consumer
   loop with the same values it builds today.
3. Update the test-only helper `envelope_to_exchange` in `lib_tests.rs`
   to call `fill_request_message` instead of repeating the header-copy
   loop.
4. Add all four tests listed below (the three helper/predicate tests and
   the wire test) against the red baseline.
5. Run the four tests and record the red output: the predicate test
   fails (stub false), the facts test fails (client `camel*` headers
   overwrite or delete consumer facts), the wire test fails (the spoofed
   header changes `CamelHttpPath` and filtered names reach the exchange);
   the conversion test passes as a no-drift baseline.
6. Implement the fix: in `fill_request_message` (a) copy client headers
   first, skipping any name where `is_camel_namespace(k.as_str())` is
   true, before any consumer fact; (b) set `CamelHttpMethod`,
   `CamelHttpPath`, `CamelHttpQuery`; (c) set each header from the
   existing `path_param_headers(path_params)` unchanged. Keep the copy
   rules unchanged: `title_case_header(k.as_str())`, only values where
   `v.to_str()` is `Ok`, and `Message::set_header` replacement. Do not
   modify the `envelope.headers` map that feeds authentication.
7. Implement `is_camel_namespace`:
   `name.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("camel"))`
   (remove the stub).
8. Edit `docs/adr/0057-http-header-emission-policy.md`: add Decision 6
   "Consumer request direction rule" with the wording from `design.md`
   "ADR-0057 addendum". Extend the ADR scope statement that says the ADR
   governs emission only, so it covers the consumer request direction
   rule too. Use the `ste-writing` skill for the prose.
9. Edit `crates/components/camel-http/CONTEXT.md` "Exchange data" section
   (lines 5-9) to document that the consumer drops inbound `Camel*`
   request headers from the exchange header map (case-insensitive `camel`
   prefix) and that boundary authentication still reads the raw inbound
   header map. Use the `ste-writing` skill for the prose.
10. Run `cargo fmt --check --all`, `cargo clippy -p camel-component-http
    --all-targets -- -D warnings`, and `cargo test -p camel-component-http`.

### Tests

- `camel_namespace_prefix_matches_case_insensitively`
  - setup: none.
  - action: call `crate::header_policy::is_camel_namespace` with
    `"camelhttppath"`, `"CamelHttpPath_id"`, `"CaMeLFoo"`, `"x-camel"`,
    `"came"`, `""`.
  - assert: true for the first three; false for the last three.
  - command: `cargo test -p camel-component-http --lib camel_namespace_prefix_matches_case_insensitively`
  - expected: FAIL on the red baseline (stub false); PASS after the fix.
- `client_camel_headers_never_displace_consumer_facts`
  - setup: `HeaderMap` with `camelhttppath: /evil`,
    `camelhttppath_id: ../x`, `CamelCustom: y`, `CaMeLFoo: z`,
    `X-Foo: bar`; `Message::default()`; `method = "GET"`, `path =
    "/users/42"`, `query = "q=1"`, `path_params = {"id" -> "42"}`.
  - action: `fill_request_message(&mut msg, &headers, "GET", "/users/42",
    "q=1", &path_params)`.
  - assert: `msg.header("CamelHttpPath").and_then(Value::as_str) ==
    Some("/users/42")`; `msg.header("CamelHttpPath_id").and_then(Value::as_str)
    == Some("42")`; `msg.header("CamelHttpMethod").and_then(Value::as_str)
    == Some("GET")`; `msg.header("CamelHttpQuery").and_then(Value::as_str)
    == Some("q=1")`; `msg.header("X-Foo").and_then(Value::as_str) ==
    Some("bar")`; `msg.header_ic("CamelCustom").is_none()`;
    `msg.header_ic("CaMeLFoo").is_none()`;
    `msg.header_ic("camelhttppath").and_then(Value::as_str) ==
    Some("/users/42")`.
  - command: `cargo test -p camel-component-http --lib client_camel_headers_never_displace_consumer_facts`
  - expected: FAIL on the red baseline; PASS after the fix.
- `client_header_conversion_and_duplicates_unchanged`
  - setup: `HeaderMap` with two explicit appends under differently cased
    spellings: `headers.append(HeaderName::from_bytes(b"X-Foo").expect("valid header name"), HeaderValue::from_static("first"))`
    then `headers.append(HeaderName::from_bytes(b"x-foo").expect("valid header name"), HeaderValue::from_static("second"))`;
    a header `X-Bad` whose value is
    `HeaderValue::from_bytes("café".as_bytes()).expect("valid header value")`;
    a header `X-Tab` whose value is
    `HeaderValue::from_bytes(b"a\tb").expect("valid header value")`;
    `X-Good: ok`.
  - action: `fill_request_message` with a path and no path params.
  - assert: `msg.header("X-Foo").and_then(Value::as_str) ==
    Some("second")` (later appended value wins);
    `msg.header("X-Bad").is_none()` (`to_str()` rejects valid non-ASCII
    UTF-8 bytes); `msg.header("X-Tab").and_then(Value::as_str) ==
    Some("a\tb")` (horizontal tab accepted);
    `msg.header("X-Good").and_then(Value::as_str) == Some("ok")`.
  - command: `cargo test -p camel-component-http --lib client_header_conversion_and_duplicates_unchanged`
  - expected: PASS on the red baseline too (proves no conversion drift).
- `wire_spoofed_camel_headers_do_not_change_facts`
  - setup: `#[allow(clippy::await_holding_lock)]`,
    `lock_registry_test_mutex()`, staged listener on `127.0.0.1:0`,
    `HttpConsumer::new` with `max_inflight_requests: 16` for `/echo`,
    `StartupSignal` pair, pipeline channel receiver, and a test
    authenticator that accepts `secret` and records the token it saw.
    Build the kernel with
    `SecurityContext::from_plan(plan).with_providers(Arc::new(registry))`
    where `plan` is `RouteSecurityPlan { access_mode:
    AccessMode::Authenticated, provider_ref: Some("test".into()),
    transport: TransportId::Http, credential_sources:
    vec![CredentialSource::Header { name: "CamelApiKey".into() }],
    audience_binding: None }`;
    call
    `consumer.set_security_context(SecurityContext::from_plan(plan).with_providers(provider_registry))`
    before spawning `consumer.start(ctx)`.
  - action: await readiness on `StartupSignal` inside
    `tokio::time::timeout`; run the real
    `client.get(format!("http://127.0.0.1:{port}/echo"))` request (with
    the four `.header(name, value)` calls) concurrently with the
    pipeline reply using `tokio::join!`: one arm sends the GET with
    headers `camelhttppath: /evil`, `CaMeLFoo: x`, `X-Foo: bar`,
    `CamelApiKey: secret`, the other arm receives the `ExchangeEnvelope`
    from the pipeline channel inside `tokio::time::timeout`, captures the
    header observations from `envelope.exchange.input` before replying
    (the `CamelHttpPath` string, the `X-Foo` string, whether
    `header_ic("CaMeLFoo")` is none, whether `header_ic("CamelApiKey")`
    is none, and the `header_ic("camelhttppath")` string), then takes the
    reply sender with
    `envelope.reply_tx.take().expect("pipeline reply sender")` and sends
    `Ok(envelope.exchange)` on it. Wrap the joined result in
    `tokio::time::timeout`. After assertions, cancel the token and join
    the consumer task inside `tokio::time::timeout`.
  - assert: HTTP status 200; the test authenticator recorded
    `Some("secret")` (authentication succeeded from the raw map); the
    captured values satisfy `CamelHttpPath == Some("/echo")`,
    `X-Foo == Some("bar")`, `header_ic("CaMeLFoo").is_none()`,
    `header_ic("CamelApiKey").is_none()`, and
    `header_ic("camelhttppath") == Some("/echo")`.
  - command: `cargo test -p camel-component-http --lib wire_spoofed_camel_headers_do_not_change_facts`
  - expected: FAIL on the red baseline; PASS after the fix.

### Acceptance

- The four tests pass and `cargo test -p camel-component-http` exits 0.
- `cargo test -p camel-integration-test` and
  `cargo test -p camel-integration-test --features http` exit 0.
- `cargo clippy -p camel-component-http --all-targets -- -D warnings`
  exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo xtask lint-test-sleep`, `cargo xtask lint-unbounded-wait`, and
  `cargo xtask lint-no-free-port` exit 0.
- `openspec validate http-consumer-facts-and-tasks --type change
  --strict --json` exits 0.
- ADR-0057 contains Decision 6 with the inbound `Camel*` filter and
  consumer fact precedence, and its scope statement covers the request
  direction.
- `crates/components/camel-http/CONTEXT.md` documents the exchange-only
  `Camel*` filter and that authentication reads the raw headers.
- No test uses `tokio::time::sleep` or binds a port other than a staged
  `127.0.0.1:0` listener.

- [x] 1.1

## Task 1.2: RequestEnvelope owns the inflight permit and the task stops on reply closure (#21)

### Files

- `crates/components/camel-http/src/lib.rs` (modified)
- `crates/components/camel-http/src/lib_tests.rs` (modified)

### Steps

1. First extract only: move the per-request task body from the
   `tokio::spawn` in `HttpConsumer::start` into a crate-private
   synchronous preparation function that returns the owned async future:

   ```rust
   fn process_request(
       envelope: RequestEnvelope,
       sender: tokio::sync::mpsc::Sender<camel_component_api::ExchangeEnvelope>,
       kernel: Option<Arc<HttpKernelAuth>>,
       cancel: tokio_util::sync::CancellationToken,
       route_path: String,
       error_mapping: Option<HttpErrorMapping>,
       claim: Option<camel_component_api::InFlightClaim>,
   ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
   ```

   The synchronous part moves into `process_request` everything the
   current loop/spawn body builds from the dequeued `RequestEnvelope`:
   the exchange header/body construction, `record_request_content_type`,
   the OpenTelemetry extraction block, and the raw auth input
   preparation (the cloned raw header map and the parsed `auth_uri`).
   It then returns `Box::pin` of an `async move` block that holds the
   rest of the request handling. Keeping the OpenTelemetry extraction synchronous
   preserves the caller's active tracing context: today the extraction
   runs before `tokio::spawn`, before the task context can change. Keep
   behavior identical to today: no permit in `RequestEnvelope` yet, no
   closed-reply select arms. Keep `InFlightClaim` creation at the
   acceptance dequeue in the consumer loop. In the consumer loop call
   `tokio::spawn(process_request(envelope, ctx.sender(), kernel.clone(), cancel_token.clone(), path.clone(), error_mapping.clone(), claim))`;
   argument evaluation runs the synchronous preparation in the loop task
   before the spawn, and `ctx.sender()` supplies the owned sender (drop
   the old local `sender` binding). When destructuring the envelope
   inside `process_request`, bind `mut reply_tx` because
   `oneshot::Sender::closed()` needs `&mut self`.
2. Add the four tests listed below against this extracted, unchanged
   behavior. Construct `RequestEnvelope` directly without a permit in the
   direct-drive tests (test 1 uses the real `dispatch_handler`).
3. Run the four tests and record the behavioral red output (no symbol or
   compile errors): test 1 fails because the permit dies with the dropped
   handler so the second dispatch is not 503; test 2 fails because the
   task never returns while authn is pending; test 3 fails because the
   task stays parked while the channel is full; test 4 fails because the
   envelope is still enqueued with a closed receiver.
4. Add `pub permit: tokio::sync::OwnedSemaphorePermit` to
   `RequestEnvelope`. In `dispatch_handler`, rename the local `_permit`
   binding (the `match Arc::clone(&state.inflight).try_acquire_owned()`
   result) to `permit` and move `permit` into the `RequestEnvelope`
   literal built at the send point. Keep the 503-on-`try_acquire_owned`
   failure and the `Content-Length` 413 pre-check before the permit
   acquisition. A failed `sender.send` drops the envelope and its permit.
5. In `process_request`, destructure `RequestEnvelope` and bind
   `permit: _permit`, then move `_permit` into the returned
   `async move` block (for example `let _permit = _permit;` inside the
   async block) so the permit lives until the returned future completes,
   not until the synchronous preparation returns.
6. Wrap the boundary-authentication await and the
   `sender.send(exchange_envelope).await` in `tokio::select!` with
   `biased;` and a first arm `_ = reply_tx.closed() => return,` as in
   `design.md` "Permit ownership". Keep the existing log lines and reply
   mapping for authentication results outside the select. After
   admission, keep awaiting the pipeline reply (`rx.await`) without a
   closed arm, so the permit stays held while the pipeline runs and the
   enqueued envelope is never revoked.
7. Update the direct-drive test fixtures in tests 2-4 to provide a
   permit on the constructed `RequestEnvelope` (a semaphore of 1 with
   `try_acquire_owned()`), keep a `sender` clone alive in each test,
   re-run the four tests and confirm all pass.
8. Update the doc comment on `CONSUMER_REQUEST_TIMEOUT`
   (`lib.rs:1531-1537`) to clarify that the 30 s timeout bounds the Axum
   handler future and its reply side, not the lifetime of an
   already-admitted per-request task. The permit now bounds that task.
   Keep the 30 s value unchanged.
9. Run `cargo fmt --check --all`, `cargo clippy -p camel-component-http
   --all-targets -- -D warnings`, and `cargo test -p camel-component-http`.

### Tests

- `inflight_permit_held_after_handler_drop_until_task_ends`
  - setup: `HttpRouteRegistry::new()` with two routes registered on the
    same `AppState` (`max_inflight_requests = 1`; semaphore of 1):
    `/permit-drop` on channel `(tx1, rx1)` and `/sibling` on channel
    `(tx2, rx2)`; pipeline channel `(ptx, prx)` capacity 4.
  - action: poll `dispatch_handler(State(state.clone()),
    consume_request("GET", "/permit-drop"))` with a noop waker until
    `Pending`; take the `RequestEnvelope` from `rx1` with `try_recv`;
    let `let mut task = process_request(envelope, ptx.clone(), None,
    token.clone(), "/permit-drop".into(), None, None)` (the returned
    pinned future); poll `task.as_mut()` once and receive the pipeline
    `ExchangeEnvelope` from `prx`
    inside `tokio::time::timeout`, holding its `reply_tx`; drop the
    dispatch future; poll `task.as_mut()` again with a noop waker and
    require `Pending`; pin a sibling dispatch
    `let mut sibling = Box::pin(dispatch_consume_request(state.clone(),
    consume_request("GET", "/sibling")))` and save its first poll result
    `first = poll(sibling)`; check `rx2.try_recv()` first; use `first`
    directly when it is `Poll::Ready`, and only poll-await `sibling`
    inside a bounded timeout when `first` is `Pending`; send
    `Ok(exchange)` on the held pipeline `reply_tx`; await
    `tokio::time::timeout(Duration::from_secs(2), task)`; spawn a third
    `dispatch_consume_request(state.clone(),
    consume_request("GET", "/permit-drop"))`, receive its dispatcher
    `RequestEnvelope` from `rx1` inside a bounded timeout, answer its
    `reply_tx` with `HttpReply { status: 200, headers: Vec::new(),
    body: HttpReplyBody::Bytes(bytes::Bytes::from_static(b"ok")),
    failed: false }`, and await the spawned response inside a bounded
    timeout.
  - assert: after the first poll of `sibling`, `rx2.try_recv()` is
    `Err(Empty)` (no dispatch envelope for the sibling route; on the
    broken baseline the polled sibling enqueues and the assertion fails
    before any timeout); the saved `first` result or the bounded poll
    yields status == 503 and `sibling` is never polled after `Ready`;
    the post-handler poll of `task` returned `Pending`; the held
    pipeline `reply_tx` send succeeds; the pinned task completes without
    panic; the third dispatch status == 200.
  - command: `cargo test -p camel-component-http --lib inflight_permit_held_after_handler_drop_until_task_ends`
  - expected: FAIL on the extracted baseline (second dispatch not 503);
    PASS after the fix.
- `closed_reply_during_authn_sends_no_envelope`
  - setup: a test `TokenAuthenticator` with a `started` oneshot sender
    and a release `oneshot::Receiver`; it records the token into an
    `Arc<Mutex<Option<String>>>`, sends `started`, then awaits the
    release; `ProviderRegistry` registering `"slow"` with that
    authenticator; `RouteSecurityPlan { access_mode: Authenticated,
    provider_ref: Some("slow".into()), transport: TransportId::Http,
    credential_sources: vec![CredentialSource::AuthorizationHeader],
    audience_binding: None }`; `HttpKernelAuth { plan, providers }`;
    `RequestEnvelope` with `Authorization: Bearer tokn` and a `reply_tx`
    whose receiver is kept (the permit field is a green-phase addition in
    step 7; on the red baseline the envelope has no permit); pipeline
    channel `(ptx, prx)` capacity 1 with a second `ptx` clone kept in the
    test.
  - action: spawn `process_request` with the kernel and the `ptx` clone;
    await the `started` signal inside `tokio::time::timeout`; drop the
    reply receiver; await the task join inside `tokio::time::timeout`.
  - assert: the task join completes; the release sender's `send(())`
    returns `Err` and the test asserts that explicitly (the cancelled
    select branch dropped the authenticator future and its release
    receiver); `prx.try_recv()` is `Err(Empty)` (the clone keeps the
    channel open); the recorded token is `Some("tokn")`.
  - command: `cargo test -p camel-component-http --lib closed_reply_during_authn_sends_no_envelope`
  - expected: FAIL on the extracted baseline (task never returns); PASS
    after the fix.
- `closed_reply_while_channel_full_sends_no_envelope`
  - setup: pipeline channel `(ptx, prx)` capacity 1 pre-filled with one
    `ExchangeEnvelope` whose exchange carries a sentinel subject; keep a
    `ptx` clone in the test; a `RequestEnvelope` with a live `reply_tx`
    whose `reply_rx` is held (the permit field is a green-phase addition
    in step 7; on the red baseline the envelope has no permit).
  - action: let `let mut task = process_request(envelope, ptx.clone(),
    None, tokio_util::sync::CancellationToken::new(), "/full".into(),
    None, None)` (the returned pinned future); poll `task.as_mut()` once
    with a noop waker; drop `reply_rx`; poll `task.as_mut()` inside a
    bounded loop with `tokio::time::timeout` until it completes, without
    draining `prx` first; then read `prx`.
  - assert: the first poll returns `Pending` (blocked at admission with
    the reply open); the task completes without waiting for channel
    capacity; the first `prx.try_recv()` yields the pre-filled envelope
    identified by its sentinel subject, and the next `prx.try_recv()` is
    `Err(Empty)`.
  - command: `cargo test -p camel-component-http --lib closed_reply_while_channel_full_sends_no_envelope`
  - expected: FAIL on the extracted baseline (task stays parked while the
    channel is full); PASS after the fix.
- `closed_reply_before_admission_sends_no_envelope`
  - setup: pipeline channel `(ptx, prx)` capacity 1 empty with a `ptx`
    clone kept in the test; a `RequestEnvelope` whose `reply_tx`
    receiver is dropped before the call (the permit field is a
    green-phase addition in step 7; on the red baseline the envelope has
    no permit); no kernel.
  - action: let `let mut task = process_request(envelope, ptx.clone(),
    None, tokio_util::sync::CancellationToken::new(), "/closed".into(),
    None, None)` (the returned pinned future); poll `task.as_mut()` once
    with a noop waker; assert the queue is empty first; then assert the
    first poll returned `Poll::Ready(())`.
  - assert: `prx.try_recv()` is `Err(Empty)` before the completion
    assertion (on the broken baseline the first poll enqueues the
    envelope and waits for a pipeline reply, so the queue assertion
    fails instead of hanging in a timeout); the first poll returned
    `Ready(())`.
  - command: `cargo test -p camel-component-http --lib closed_reply_before_admission_sends_no_envelope`
  - expected: FAIL on the extracted baseline (envelope still enqueued);
    PASS after the fix.

### Acceptance

- All four tests pass; the second dispatch assertion observes HTTP 503
  from the real `dispatch_handler` path, the sibling channel stays
  empty, and the third dispatch observes 200.
- `cargo test -p camel-component-http` exits 0.
- `cargo test -p camel-component-http --features otel` exits 0
  (OpenTelemetry extraction regression for the moved preparation).
- `cargo test -p camel-integration-test` and
  `cargo test -p camel-integration-test --features http` exit 0.
- `cargo clippy -p camel-component-http --all-targets -- -D warnings`
  exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo xtask lint-test-sleep`, `cargo xtask lint-unbounded-wait`, and
  `cargo xtask lint-no-free-port` exit 0.
- `openspec validate http-consumer-facts-and-tasks --type change
  --strict --json` exits 0.
- No new `tokio::time::sleep`, no free port, and every awaited receive
  or join in the new tests is inside `tokio::time::timeout`.

- [x] 1.2
