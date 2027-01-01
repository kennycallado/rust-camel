# Design: http-consumer-facts-and-tasks

## Probes (run before writing this design)

### P-29 — inbound `Camel*` request headers in tests and examples

Commands: `rg -n '"Camel' crates/components/camel-http/tests
crates/camel-test/tests examples --glob '*.rs'` and a filtered scan of
`crates/camel-integration-test`.

Findings:

- No test or example sends an inbound HTTP request header whose name
  starts with `camel`. reqwest and hyper lower-case wire names, and no
  client call sets one.
- Every `Camel*` use is exchange-side or is a consumer-owned fact:
  - `crates/camel-test/tests/http_test.rs:685-690` asserts
    `CamelHttpMethod` and `CamelHttpPath`, both set by the consumer.
  - `crates/camel-test/tests/http_test.rs:1455` (query-source
    authentication) uses the consumer-set `CamelHttpQuery` from the URL
    query. No client header is involved.
  - `crates/camel-test/tests/integration_test.rs:3009` and
    `crates/camel-integration-test/tests/fixtures/retry-route.yaml:26-28`
    read `CamelHttpPath` and `CamelHttpQuery` as consumer facts.
  - `examples/http-server/src/main.rs` and
    `examples/rest-crud/src/main.rs` read `CamelHttpQuery` and
    `CamelHttpPath_id` as consumer facts.
  - `crates/components/camel-http/tests/http_consumer_stop_reply.rs:29`
    sets `CamelHttpResponseCode` from the route, a response direction.
- The existing producer and response filters drop `Camel*` exchange
  headers (`lib.rs:4118`, `lib.rs:4180`; tests
  `lib_tests.rs:10753-10786`). The inbound filter does not change those
  paths.

Conclusion: the inbound filter breaks no existing test or example. No
legitimate consumer input uses an inbound `Camel*` request header.

### P-21 — test shape and lint constraints

- The per-request task logic moves into a crate-private async function,
  `process_request`. A test can call it with a `RequestEnvelope`, an
  `mpsc::Sender<ExchangeEnvelope>`, and a `CancellationToken`. No socket
  and no listener are required, so `CONSUMER_REQUEST_TIMEOUT` stays a
  `const` and no port is bound.
- `lint-test-sleep` bans new sleeps in test bodies. The tests use
  `try_recv`, a channel rendezvous, and `tokio::time::timeout` around
  every awaited handle or receive.
- `lint-unbounded-wait` flags awaited channel receives and join handles.
  Every such await in the new tests sits inside `tokio::time::timeout`.

Conclusion: the task-level test is sufficient. `CONSUMER_REQUEST_TIMEOUT`
does not become injectable.

## Approach

### Header ingestion (Task 1, alert #29)

Order in the request-message builder:

1. Copy every client header whose name does NOT start with `camel`
   (ASCII case-insensitive). No header copy may overwrite a consumer
   fact.
2. Set `CamelHttpMethod`, `CamelHttpPath`, and `CamelHttpQuery`.
3. Set each `CamelHttpPath_<param>` header from the existing REST
   parameter projection (`path_param_headers`), unchanged. The projection
   collapses two parameters that differ only by case; this change leaves
   that behavior intact and tracks case-collision handling separately.
   Wire headers cannot replace the projection's output.

The filter predicate is a pure function in `header_policy.rs`:

```rust
pub(crate) fn is_camel_namespace(name: &str) -> bool {
    name.get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("camel"))
}
```

The predicate uses the Apache Camel default inbound filter: any header
name whose first five bytes equal `camel` in any letter case. This
includes `CamelHttp*` and `CamelHttpPath_<param>`. The helper lives in
the shared header-policy module (ADR-0057 consequence: one classification
module).

Existing conversion and duplicate handling stay unchanged: the copy
Title-Cases the header name, copies a value only when
`HeaderValue::to_str()` returns `Ok` (this accepts horizontal tabs and
rejects valid non-ASCII UTF-8 bytes), and `set_header` replaces
case-insensitive equivalents so a repeated field's later value wins. The
filter runs only on exchange header population. The raw
`envelope.headers` clone used for boundary authentication is untouched,
so a `Camel*` header named as a credential source still authenticates.

The request-message builder becomes a crate-private helper
`fill_request_message(msg, headers, method, path, query, path_params)`.
The per-request task calls it. Tests call it directly.

### ADR-0057 addendum

Add Decision 6, "Consumer request direction rule", to
`docs/adr/0057-http-header-emission-policy.md`. Wording:

> The consumer builds exchange headers from the inbound wire request.
> It first copies each client header whose name does not start with
> `camel` in any letter case. An inbound `Camel*` header is dropped and
> never reaches the exchange header map (Apache Camel default inbound
> filter). Non-Camel client headers keep the existing conversion: the
> name is Title-Cased, a value copies only when `HeaderValue::to_str()`
> returns `Ok`, and a repeated field's later value replaces an earlier
> case-insensitive equivalent. The consumer then sets its request facts:
> `CamelHttpMethod`, `CamelHttpPath`, `CamelHttpQuery`, and each
> `CamelHttpPath_<param>` header from the existing REST parameter
> projection. The consumer facts and projected headers win over every
> client header. Boundary authentication reads the raw inbound header
> map, not the exchange header map, so this filter does not change
> credential extraction.

### Permit ownership (Task 2, alert #21)

- `RequestEnvelope` gains `permit: tokio::sync::OwnedSemaphorePermit`.
- The permit belongs to the shared listener's semaphore
  (`AppState.inflight`, built once per `host:port` in `spawn_entry`).
  Every route on that listener shares it, so exhaustion returns 503 on
  any matched API or REST consumer route hosted there that reaches the
  permit check. Requests rejected earlier are not covered: an oversized
  declared body returns HTTP 413 before the permit check
  (`lib.rs:1784-1808`), and a co-hosted static mount bypasses that check
  (`lib.rs:1964-1968`). It is distinct from the runtime `InFlightClaim`
  (acceptance-to-completion bookkeeping with no concurrency bound).
- `dispatch_handler` acquires the permit with `try_acquire_owned()` and
  moves it into the envelope. The handler holds no copy. A failed channel
  send drops the envelope and the permit. A 503 stays in the handler.
- The consumer loop dequeues the envelope and passes it to the extracted
  `process_request` task. `process_request` binds the permit to a named
  local for the whole task scope. The permit releases only when the task
  ends.
- Before admission, the task checks `cancel.is_cancelled()` and returns
  the 503 reply. Admission means a successful enqueue into the pipeline
  channel. It then runs authentication and channel admission under
  `tokio::select!`:

  ```rust
  tokio::select! {
      biased;
      _ = reply_tx.closed() => return,
      outcome = async { /* extract + kernel_authenticate */ } => outcome,
  }
  ```

  and, for admission:

  ```rust
  tokio::select! {
      biased;
      _ = reply_tx.closed() => return,
      result = sender.send(exchange_envelope) => result,
  }
  ```

  `biased` gives `closed()` observable priority. It does not make
  closure and enqueue atomic. When closure wins, the task returns and no
  envelope is enqueued. When enqueue wins, the permit stays held until
  the task ends even if closure is observed later. A dropped
  `mpsc::Sender::send` future does not deliver the message.
- After admission, the pipeline owns the exchange. The task awaits the
  pipeline reply (`rx.await`) and holds the permit until the pipeline
  answers and the task ends. A stalled route keeps its permit, so a new
  request fails `try_acquire_owned()` with 503 instead of piling up.

### Named deterministic tests

Task 1 (unit, `lib_tests.rs` or `header_policy.rs` tests):

- `camel_namespace_prefix_matches_case_insensitively`: predicate true
  for `camelhttppath`, `CamelHttpPath_id`, `CaMeLFoo`; false for
  `x-camel`, `came`, and the empty string.
- `client_camel_headers_never_displace_consumer_facts`: headers
  `camelhttppath: /evil`, `camelhttppath_id: ../x`, `CamelCustom: y`,
  `CaMeLFoo: z`, `X-Foo: bar`; path `/users/42`, query `q=1`, param
  `id=42`; assert `header("CamelHttpPath") == "/users/42"`,
  `header("CamelHttpPath_id") == "42"`,
  `header("CamelHttpMethod") == "GET"`,
  `header("CamelHttpQuery") == "q=1"`, `header("X-Foo") == "bar"`,
  `header_ic("CamelCustom")` is `None`, `header_ic("CaMeLFoo")` is
  `None`, and `header_ic("camelhttppath")` returns `/users/42` (the
  colliding name resolves to the generated consumer fact, not absence).
- `client_header_conversion_and_duplicates_unchanged`: a value with valid
  non-ASCII UTF-8 bytes (for example `café`) is rejected by
  `HeaderValue::to_str()` and skipped; a value containing a horizontal tab
  is accepted and copied; two values appended to one header field keep
  the later value, and an appended lowercase duplicate of a different
  header name replaces the earlier case-insensitive entry.
- Wire test `wire_spoofed_camel_headers_do_not_change_facts`: staged
  listener and `StartupSignal` (no sleep, no free port); route with kernel
  plan `Authenticated`, credential source `Header { name: "CamelApiKey" }`,
  and a test authenticator accepting `secret`; real client GET `/echo`
  with headers `camelhttppath: /evil`, `CaMeLFoo: x`, `X-Foo: bar`,
  `CamelApiKey: secret`; pipeline captures the exchange; assert the
  authenticator ran (authentication succeeded), `CamelHttpPath == "/echo"`,
  `X-Foo == "bar"`, and `header_ic` finds no `camelfoo`/`caMelfoo` or
  `CamelApiKey` entry in the exchange headers.

Task 2 (unit, socket-free, `lib_tests.rs`):

- `inflight_permit_held_after_handler_drop_until_task_ends`: dispatcher
  harness `lib_tests.rs:12256-12282` with `maxInflightRequests=1` and a
  registered route. Poll `dispatch_handler` until it parks; receive its
  `RequestEnvelope`; start `process_request` while the handler stays
  alive, and receive the pipeline envelope on the pipeline channel.
  Hold that envelope's reply sender without replying. Drop the dispatch
  handler future (simulates the timeout layer). Assert a second dispatch
  returns HTTP 503. Then send the pipeline reply on the held sender, join
  the task bounded, and drive a third dispatch to HTTP 200 (polling the
  handler while answering its envelope for the third request).
- `closed_reply_during_authn_sends_no_envelope`: kernel plan is
  `Authenticated` with a test `TokenAuthenticator` that signals start and
  waits on a one-shot. Spawn `process_request` with an `Authorization`
  header, wait for the start signal, drop the reply receiver, join the
  task bounded, assert no envelope on the pipeline channel, and assert
  the authenticator saw the raw header token.
- `closed_reply_while_channel_full_sends_no_envelope`: pipeline channel
  capacity 1 pre-filled with one envelope; reply receiver stays open;
  poll `process_request` until it parks at admission. Then close the reply
  receiver and require the task to complete within a bounded timeout
  without draining the channel. Assert `try_recv` returns the original
  pre-filled envelope and the next `try_recv` is empty.
- `closed_reply_before_admission_sends_no_envelope`: reply receiver
  already dropped, no kernel; run `process_request` to completion; assert
  the pipeline channel stays empty.

### Spec capability choice

- `http-emission-correctness` owns the header emission policy and ADR-0057
  direction rules. The inbound `Camel*` filter and the fact-wins order
  add an `ADDED` requirement there.
- `camel-http` owns the `maxInflightRequests` bound requirement. The
  permit lifetime and admission-stop rule add an `ADDED` requirement
  there.

Canonical specs are not edited. The archive step syncs deltas at merge.

## Affected crates

- `camel-http` (`crates/components/camel-http/src/lib.rs`,
  `header_policy.rs`, `lib_tests.rs`): filter predicate, request-message
  helper, `RequestEnvelope` permit, extracted per-request task, tests.
- `camel-integration-test`: no source change. Both T3 lanes still run per
  ruling §T3: `cargo test -p camel-component-http` and
  `cargo test -p camel-integration-test --features http` (plus
  `cargo test -p camel-integration-test`). The socket-free regression
  tests do not replace either lane.
- `docs/adr/0057-http-header-emission-policy.md`: Decision 6 addendum.

## Architecture boundaries

This change stays inside the Components boundary. It does not touch the
Runtime, DSL, Services, Language, or Function crates. The dispatcher and
consumer remain equal peers of the existing HTTP transport. ADR-0032 is
honored because an untrusted wire header can no longer replace transport
facts. ADR-0061 boundary authentication still reads the raw header map
and URI, not the exchange header map, so authentication is unchanged.

## Risk

- Tests that construct `RequestEnvelope` need a permit. No existing test
  builds one directly. The sole construction site is `dispatch_handler`.
- The extracted task keeps all existing reply mapping paths. The only
  behavior change is the closed-reply early return and the permit
  lifetime.
