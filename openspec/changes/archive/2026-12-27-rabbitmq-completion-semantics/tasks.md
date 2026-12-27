# Tasks: rabbitmq-completion-semantics

Execution order is sequential: `1.1 → 1.2 → 1.3 → 1.4 → 1.5 → 1.6`.
Dependencies: all tasks are independent edits except 1.6 (verification after
all). Single-phase change. Scope: `crates/components/camel-rabbitmq/**` and
`openspec/changes/rabbitmq-completion-semantics/**` only. No production module
change; no default change.

Canonical requirement coverage (`delivery-completion-semantics`):
- `RabbitMQ producer completion semantics` — scenarios "Cached channel confirm
  timeout is unknown and best-effort closed" and "RabbitMQ timeout invalidates
  the channel" → tasks 1.1, 1.2; "InOut post-publish confirm timeout is unknown"
  and "Mandatory channel confirm timeout..." are recorded untested-by-fixture
  limitations in `design.md` and docs (task 1.5); "Confirm within bound is
  success" / "Mandatory unroutable..." / "Disconnected bound" already covered
  by existing tests; "Channel preparation bound" and "InOut lane timeout" are
  only PARTIALLY tested by existing tests and remain source-inspected
  (`concurrent_confirm_timeouts_complete_within_bound` aborts channel
  preparation before its `PRODUCER_OPEN_BOUND` deadline, and `src/reply.rs`
  lane admission is cancelled rather than allowed to expire in the existing
  test) — no scope expansion in this slice.
- `RabbitMQ consumer settlement semantics` — scenario "Stale tag is dropped for
  redelivery" and `rabbitmq-component` "Reconnect safety for delivery tags"
  ("stale tag after broker restart is dropped") → tasks 1.3, 1.4.
- `Failure uncertainty and duplicate contract` — "Unknown delivery is
  explicit", "No route-level publish resend" (source-inspected no-retry),
  "Redelivery is conditional per component" → tasks 1.1, 1.2, 1.3.
- `Timeouts cancellation and shutdown contract` — "RabbitMQ timeout invalidates
  the channel" → task 1.2.
- `Observable signals contract` — RabbitMQ `consume` success observation on an
  applied disposition (stale tag records none) → tasks 1.3, 1.4.
- `Backend capability matrix` — "Defaults are unchanged by the contract" →
  task 1.2 (`completion_contract_defaults_unchanged`).
- `rabbitmq-component` `Publisher confirms are always enabled` → tasks 1.1,
  1.2, 1.5.

Test-double and harness notes:
- `RecordingRuntimeObservability::new(enabled)` returns `Arc<Self>`; clone it
  into the producer/consumer and keep the handle for assertions. Its `ops()`
  returns `Vec<(String, String, String)>` and `errors()` returns
  `Vec<(String, String)>`, so compare with `("rabbitmq".to_string(), ...)`
  tuples, not `&str` tuples.
- `CamelError::ProcessorError(String)` renders as `Processor error: {0}`; test
  assertions that need the exact text match the variant and compare the inner
  string, or include the prefix in a `to_string()` comparison.
- Filtered cargo test commands that match zero tests exit 0 (`0 tests run`) —
  they are NOT a compile-failure baseline. Confirm a test exists by
  `cargo test -p camel-component-rabbitmq --lib -- --list | grep <name>` (or
  `--test <binary> -- --list`), and require at least one matched test in every
  filtered run.

## crate: camel-component-rabbitmq

### Task 1.1: Producer confirm-timeout unknown-delivery acceptance test

**Files:**
- `crates/components/camel-rabbitmq/tests/publisher_confirms.rs` (modified)

**Steps:**
1. Extend the `camel_api` import with `CamelError`, and the
   `camel_component_api::test_support` import with
   `RecordingRuntimeObservability` (keep `NoopRuntimeObservability` for the
   existing tests).
2. Add bounded helpers above the tests, next to `unique`/`component_for`:
   - `const RECV_BOUND: Duration = Duration::from_secs(20);` and
     `const RPC_BOUND: Duration = Duration::from_secs(30);`
   - `async fn basic_get(channel: &lapin::Channel, queue: &str, no_ack: bool)
     -> Option<lapin::message::BasicGetMessage>`: wrap
     `channel.basic_get(ShortString::from(queue), BasicGetOptions { no_ack })`
     in `tokio::time::timeout(RECV_BOUND, ...)` and `.expect` both the timeout
     and the lapin result.
   - `async fn wait_for_payload(channel: &lapin::Channel, queue: &str,
     expected: &[u8]) -> lapin::message::BasicGetMessage`: bounded poll with
     `tokio::time::timeout(RECV_BOUND, async { loop { if let Some(message) =
     basic_get(channel, queue, true).await && message.data == expected {
     return message; } tokio::task::yield_now().await; } })` (a let-chain, so
     clippy `collapsible_if` is not triggered); `.expect` the timeout and
     return the matched message. Non-matching messages are consumed and
     discarded.
3. EXTEND the EXISTING `confirm_timeout_fails_exchange` test (do not add a
   duplicate pause test; it already warms the producer, pauses the broker, and
   checks the confirm timeout):
   - Wrap its `fx.declare_queue(&queue)` in
     `tokio::time::timeout(RPC_BOUND, ...).await.expect("declare_queue must
     return within the bound")`; rename `_channel` to `channel`.
   - Use the recorder: replace the producer's runtime with
     `let rt = RecordingRuntimeObservability::new(true); let rt_dyn:
     Arc<dyn RuntimeObservability> = rt.clone();` and
     `endpoint.create_producer(rt_dyn, &ProducerContext::default())`.
   - Wrap the warmup `producer.call(...)` in
     `tokio::time::timeout(Duration::from_secs(10), ...)` and assert both
     awaits; then assert `rt.ops() == vec![("rabbitmq".to_string(),
     "publish".to_string(), "success".to_string())]`; then drain the warmup
     with `wait_for_payload(&channel, &queue, b"warmup").await`.
   - Wrap the paused `producer.call(...)` in its own
     `tokio::time::timeout(Duration::from_secs(5), ...)` capturing the outer
     `Result`; capture `elapsed`; call `fx.unpause()` BEFORE unwrapping and
     asserting, so a hung call still unpauses before any panic.
   - Keep the existing error assertions (`error.to_string()` contains
     `confirm`, `exchange`, and the queue name); additionally match
     `let CamelError::ProcessorError(inner) = &error else { panic!("expected
     ProcessorError, got {error:?}") };` and `assert_eq!(inner,
     &format!("rabbitmq publish confirm timed out awaiting the broker confirm
     for exchange '' routing key '{queue}'"))`.
   - Keep/update the bounded-call sanity window to `elapsed >=
     Duration::from_millis(900)` and `elapsed < Duration::from_millis(3500)`
     (the separate 1 s close bound is measured by task 1.2 — this test stays
     focused on delivery uncertainty).
   - Assert `rt.ops() == vec![("rabbitmq","publish","success"),
     ("rabbitmq","publish","failure")]` (warmup success then the one recorded
     failure) and `rt.errors() == vec![("rabbitmq","e:rabbitmq:publish")]`.
   - After unpause, call `wait_for_payload(&channel, &queue, b"stalled").await;`
     — the bounded read returns only after the `stalled` payload is observed on
     the queue (no redundant `assert_eq!` on the matched payload); the read
     itself proves the timed-out publish was delivered, so expiry does not
     prove nondelivery. Assert `rt.ops()` is still the same two-element vector
     (no extra component publish call).
   Do not assert zero wire retries or run an extra empty `basic_get`; no-retry
   is a source-inspected contract (see `design.md`).

**Tests:**
- `confirm_timeout_fails_exchange` (extended existing test in
  `tests/publisher_confirms.rs`): setup = fixture broker, declared queue,
  one-broker producer with `confirmTimeout=1000` and
  `RecordingRuntimeObservability::new(true)`, warmup publish drained; action =
  pause broker, bounded publish `stalled`, unpause, bounded `basic_get` for the
  stalled payload; assert = `CamelError::ProcessorError(inner)` with inner
  exactly `rabbitmq publish confirm timed out awaiting the broker confirm for
  exchange '' routing key '{queue}'` (plus the existing contains assertions),
  elapsed in `[900 ms, 3500 ms)` (bounded call sanity; close bound is task
  1.2's separate interval check), ops = `[publish/success, publish/failure]`,
  errors = `[("rabbitmq","e:rabbitmq:publish")]`, bounded read observes the
  `stalled` payload after unpause, ops unchanged. Commands: compile `cargo test
  -p camel-component-rabbitmq --no-run`; existence `cargo test -p
  camel-component-rabbitmq --test publisher_confirms -- --list | grep -q
  confirm_timeout_fails_exchange`; Docker runtime `RABBITMQ_ITEST=1 cargo test
  -p camel-component-rabbitmq --test publisher_confirms
  confirm_timeout_fails_exchange` (must run 1 test). Expected before edit: the
  test exists and runs 1 test but lacks the recorder, warmup drain, and bounded
  queue read.

**Acceptance:**
- `cargo test -p camel-component-rabbitmq --no-run` exits 0.
- `cargo clippy -p camel-component-rabbitmq --all-targets -- -D warnings` exits 0.
- The filtered test command runs 1 matched test (not `0 tests run`).
- No file outside `tests/publisher_confirms.rs` is modified by this task.
- Runtime execution is deferred to a Docker-capable `RABBITMQ_ITEST=1` run (no
  CI workflow today); compile is not runtime evidence.

- [x] 1.1

### Task 1.2: Producer cache-invalidation regression and local unit coverage

**Files:**
- `crates/components/camel-rabbitmq/src/producer/tests.rs` (modified)

**Steps:**
1. Extend the `camel_component_api::test_support` import with
   `NoopRuntimeObservability`.
2. Add bounded helpers in this test module:
   - `const RECV_BOUND: Duration = Duration::from_secs(20);` and
     `const RPC_BOUND: Duration = Duration::from_secs(30);` (use distinct
     local names if a conflict with an existing import appears).
   - `async fn poll_basic_get(channel: &lapin::Channel, queue: &str) ->
     Option<lapin::message::BasicGetMessage>` wrapping
     `channel.basic_get(ShortString::from(queue), BasicGetOptions {
     no_ack: true })` in `tokio::time::timeout(RECV_BOUND, ...)`; `.expect` both
     timeout and result.
   - `async fn wait_for_payload(channel: &lapin::Channel, queue: &str,
     expected: &[u8]) -> lapin::message::BasicGetMessage`: bounded poll
     `tokio::time::timeout(RECV_BOUND, async { loop { if let Some(message) =
     poll_basic_get(channel, queue).await && message.data == expected {
     return message; } tokio::task::yield_now().await; } })` (a let-chain, so
     clippy `collapsible_if` is not triggered); `.expect` the timeout and
     return the matched message.
3. Add `#[tokio::test] async fn
   confirm_timeout_invalidates_cache_before_unpause_and_next_publish_uses_same_connection()`:
   - `let Some(fx) = docker_fixture::require_fixture() else { return; };`
   - `let suffix = format!("{}-{}", std::process::id(), docker_fixture::nanos());
     let queue = format!("cache-invalidation-{suffix}"); let (_raw_conn, channel)
     = tokio::time::timeout(RPC_BOUND, fx.declare_queue(&queue)).await
     .expect("declare_queue must return within the bound");`
   - Build a real manager and publisher:
     `let broker = RabbitBrokerConfig { url: fx.amqp_url.clone(), username:
     None, password: None, vhost: None, tls: None }; let manager =
     Arc::new(RabbitConnectionManager::try_from_broker_config("test", &broker,
     rabbitmq_reconnect_default()).expect("test broker config must be valid"));
     let config = RabbitEndpointConfig::from_uri(&format!("rabbitmq:default?queue={queue}&confirmTimeout=1000"))
     .expect("URI parses"); let rt: Arc<dyn RuntimeObservability> =
     Arc::new(NoopRuntimeObservability); let mut producer =
     RabbitProducer::new(config, Arc::clone(&manager), rt);`
   - Warmup: wrap `Service::call(&mut producer,
     Exchange::new(Message::new(Body::Text("warmup".to_string()))))` in
     `tokio::time::timeout(Duration::from_secs(10), ...)` and `.expect` both;
     then `wait_for_payload(&channel, &queue, b"warmup").await` drains it.
   - Read the cache via the private seam:
     `let (original_channel, generation) = { let guard =
     lock_cache(&producer.channel); let (channel, generation) =
     guard.as_ref().cloned().expect("warmup must cache the confirm channel");
     (channel, generation) }; let original_id = original_channel.id();`
   - `fx.pause();` start a close-transition watcher before the publish:
     `let watched = original_channel.clone(); let close_watch =
     tokio::spawn(async move { tokio::time::timeout(Duration::from_secs(5),
     async { loop { if watched.status().closing() { return
     tokio::time::Instant::now(); } tokio::task::yield_now().await; } }).await
     .expect("close transition must occur within 5 s") });` — it returns the
     instant the retained channel enters `Closing`, i.e. when the confirm wait
     ended and the bounded close attempt started.
   - Then wrap the publish body `timed-out` in its own bound:
     `let start = tokio::time::Instant::now(); let timed_out_call =
     tokio::time::timeout(Duration::from_secs(4), Service::call(&mut producer,
     Exchange::new(Message::new(Body::Text("timed-out".to_string()))))).await;
     let returned_at = tokio::time::Instant::now(); let cache_after_timeout =
     lock_cache(&producer.channel).as_ref().cloned(); let original_closing =
     original_channel.status().closing(); fx.unpause(); let timed_out =
     timed_out_call.expect("confirm timeout plus bounded close must return
     within 4 s"); let close_started =
     tokio::time::timeout(Duration::from_secs(6), close_watch).await
     .expect("close watcher must finish within the bound").expect("close
     watcher must not panic"); let confirm_wait =
     close_started.duration_since(start); let close_wait =
     returned_at.duration_since(close_started);` (capture the outer timeout
     `Result`, timestamps, and cache/status snapshots, unpause, then
     unwrap/assert).
   - Assert `let Err(error) = timed_out else { panic!("stalled confirm must
     fail") };`; match `CamelError::ProcessorError(inner)` and `assert_eq!(inner,
     &format!("rabbitmq publish confirm timed out awaiting the broker confirm
     for exchange '' routing key '{queue}'"))`; assert the two intervals
     separately with explicit scheduling slack:
     `confirm_wait >= Duration::from_millis(900)` and `confirm_wait <
     Duration::from_millis(1500)` (the 1 s confirm wait really elapsed, not an
     immediate timeout), then `close_wait >= Duration::from_millis(900)` and
     `close_wait < Duration::from_millis(1500)` (the close attempt is bounded
     near 1 s; a regressed 2 s close fails the ceiling); assert `cache_after_timeout.is_none(),
     "confirm timeout must invalidate the cached channel"`; assert
     `original_closing, "the bounded close attempt must have started (channel
     closing, not connected)"` (`ChannelStatus::closing()` is `Closing |
     Reconnecting`; the close was attempted while the broker was paused and
     timed out at `CHANNEL_CLOSE_BOUND`, leaving the state `Closing`).
   - Wrap the next publish (body `after-timeout`) in
     `tokio::time::timeout(Duration::from_secs(15), Service::call(&mut
     producer, ...)).await.expect("next publish must return within the
     channel-preparation bound").expect("next publish must succeed on a fresh
     confirm channel")`.
   - Read the cache again via `lock_cache(&producer.channel)` (`as_ref().cloned()`):
     assert `Some((fresh, fresh_generation))` with `fresh.id() != original_id`,
     `fresh_generation == generation`, and `assert_eq!(manager.current_generation(),
     generation, "the fresh channel must reuse the same connection generation
     (no reconnect)")`.
   - `wait_for_payload(&channel, &queue, b"after-timeout").await;`
4. Add `#[test] fn completion_contract_defaults_unchanged()`: parse
   `RabbitEndpointConfig::from_uri("rabbitmq:default?queue=q").expect("URI parses")`
   and assert `config.confirm_timeout == Duration::from_millis(crate::config::DEFAULT_CONFIRM_TIMEOUT_MS)`
   and `== Duration::from_millis(5000)`, `config.mandatory ==
   crate::config::DEFAULT_MANDATORY` and `== false`, `config.persistent ==
   true`, `config.requeue_on_failure == false`, `config.auto_declare ==
   crate::config::DEFAULT_AUTO_DECLARE` and `== false`, `config.prefetch == 10`,
   `config.concurrent_consumers == 1`, `config.reply_timeout ==
   Duration::from_millis(crate::config::DEFAULT_REPLY_TIMEOUT_MS)` and `==
   Duration::from_millis(30_000)`; also assert `CHANNEL_CLOSE_BOUND ==
   Duration::from_secs(1)`, `PRODUCER_OPEN_BOUND == Duration::from_secs(10)`,
   and `PUBLISH_DISCONNECTED_BOUND == Duration::from_secs(2)`.
5. Add `#[test] fn confirm_timeout_error_names_target()`:
   `let target = ("orders.exchange".to_string(), "rk-42".to_string()); let
   error: CamelError = confirm_timeout(&target).into();` match
   `let CamelError::ProcessorError(inner) = &error else { panic!("expected
   ProcessorError, got {error:?}") };` and `assert_eq!(inner, "rabbitmq
   publish confirm timed out awaiting the broker confirm for exchange
   'orders.exchange' routing key 'rk-42'")`.

**Tests:**
- `confirm_timeout_invalidates_cache_before_unpause_and_next_publish_uses_same_connection`
  (docker-gated): setup = fixture broker, durable queue, real producer with
  `confirmTimeout=1000`, warmup publish drained, cached channel + generation
  captured; action = pause broker, bounded publish `timed-out`, capture result,
  cache snapshot, and closing status before unpause, unpause, bounded publish
  `after-timeout`, inspect cache, bounded `basic_get`; assert = confirm-timeout
  `ProcessorError` inner string, separate `confirm_wait` in `[900 ms, 1500 ms)`
  and `close_wait` in `[900 ms, 1500 ms)` measured from the retained channel's
  `Closing` transition, cache snapshot `None`, original channel was
  closing before unpause, next publish `Ok` within 15 s, cache holds a different
  channel id with the SAME connection generation, manager generation unchanged,
  `after-timeout` payload on the queue. Commands: compile `cargo test -p
  camel-component-rabbitmq --no-run`; Docker runtime `RABBITMQ_ITEST=1 cargo
  test -p camel-component-rabbitmq --lib
  confirm_timeout_invalidates_cache_before_unpause_and_next_publish_uses_same_connection`
  (must run 1 test). Expected before implementation: filter matches zero tests
  (`0 tests run`, exit 0), NOT a compile failure; verify with `cargo test -p
  camel-component-rabbitmq --lib -- --list | grep -q
  confirm_timeout_invalidates_cache_before_unpause_and_next_publish_uses_same_connection`.
- `completion_contract_defaults_unchanged` (broker-free): assert = every
  contract default and bound above holds. Command: `cargo test -p
  camel-component-rabbitmq --lib completion_contract_defaults_unchanged` (must
  run 1 matched test). Expected before implementation: filter matches zero
  tests (`0 tests run`), NOT a compile failure.
- `confirm_timeout_error_names_target` (broker-free): assert = exact inner
  message and `CamelError::ProcessorError` variant. Command: `cargo test -p
  camel-component-rabbitmq --lib confirm_timeout_error_names_target` (must run
  1 matched test). Expected before implementation: filter matches zero tests
  (`0 tests run`), NOT a compile failure.

**Acceptance:**
- `cargo test -p camel-component-rabbitmq --lib completion_contract_defaults_unchanged`
  runs 1 passing test; `cargo test -p camel-component-rabbitmq --lib
  confirm_timeout_error_names_target` runs 1 passing test.
- `cargo test -p camel-component-rabbitmq --no-run` exits 0.
- `cargo clippy -p camel-component-rabbitmq --all-targets -- -D warnings` exits 0.
- No production module change (`src/producer.rs` byte-identical) and no default
  value changes.
- Docker-gated test runtime deferred to a Docker-capable `RABBITMQ_ITEST=1` run.

- [x] 1.2

### Task 1.3: Extend the consumer stale-tag acceptance test with metrics and checked replies

**Files:**
- `crates/components/camel-rabbitmq/tests/reconnect.rs` (modified)

**Steps:**
1. Update imports: `use camel_component_api::test_support::{NoopRuntimeObservability,
   RecordingRuntimeObservability};` and add `RuntimeObservability` to the
   `camel_component_api` import list.
2. Refactor `start_consumer` into a delegating wrapper: keep its signature and
   have it call a new
   `async fn start_consumer_with_rt(config: RabbitEndpointConfig, manager:
   Arc<RabbitConnectionManager>, rt: Arc<dyn RuntimeObservability>, route_id:
   &str) -> (RabbitConsumer, mpsc::Receiver<ExchangeEnvelope>,
   CancellationToken)` whose body is the existing `start_consumer` body with
   `RabbitConsumer::new(config, manager, rt)`. Existing tests keep calling
   `start_consumer` unchanged.
3. Add helper `fn answer_ok_checked(envelope: ExchangeEnvelope)`: extract
   `let ExchangeEnvelope { exchange, reply_tx, .. } = envelope; let reply_tx =
   reply_tx.expect("route dispatch must carry a reply channel");
   reply_tx.send(Ok(exchange)).expect("route reply receiver must be live");`.
   Keep the existing lenient `answer_ok` for the other tests.
4. Give the existing `publish` helper a deadline: in
   `async fn publish(channel: &Channel, queue: &str, payload: &[u8])`, wrap the
   `channel.basic_publish(...)` await in `tokio::time::timeout(RPC_BOUND,
   ...)`, `.expect("fixture basic_publish must return within the bound")` then
   `.expect("fixture basic_publish must be accepted")`; keep the confirm
   `timeout(RPC_BOUND, confirm)`.
5. Extend the EXISTING `stale_tag_after_broker_restart` test (do not add a
   duplicate restart test):
   - Replace the two `fx.declare_queue` awaits with
     `tokio::time::timeout(RPC_BOUND, fx.declare_queue(&queue)).await.expect(...)`.
   - Attach the recorder: `let rt = RecordingRuntimeObservability::new(true);
     let rt_dyn: Arc<dyn RuntimeObservability> = rt.clone();` and call
     `start_consumer_with_rt(config, Arc::clone(&manager), rt_dyn,
     "stale-tag-route").await` instead of `start_consumer`.
   - Replace all three `answer_ok(...)` calls (for `held`, `redelivered`, and
     `fresh`) with `answer_ok_checked(...)` so every route reply submission is
     asserted `Ok`.
   - After `let redelivered = recv_envelope(&mut rx).await;` and its payload
     and `rabbitmq.redelivered=true` assertions, assert
     `assert!(rt.ops().is_empty(), "the stale tag must record no consume
     outcome: {:?}", rt.ops());` (the stale disposition has already completed
     when the redelivered envelope is dispatched).
   - Keep the existing stale-tag debug marker assertion, the fresh-message
     consumption, the post-stop `live_connection` identity/generation checks
     (`Arc::ptr_eq` and `assert_eq!(final_generation, reconnected_generation)`),
     and the `PRECONDITION_FAILED`/`UNKNOWN_DELIVERY_TAG` zero-count assertion.
   - Correct the stale comment above the fresh-message block (currently "A
     valid message consumed on the SAME reconnected connection proves the stale
     tag was not applied to it (an applied stale tag would have closed that
     channel)."): state that this broker test proves broker redelivery,
     continued consumption on the same reconnected connection, and the recorded
     consume outcomes; zero ack/nack calls for a stale tag are proven by the
     broker-free `RecordingAcker` unit test (task 1.4), not by this test.
   - After `stop_consumer(&mut consumer).await;` and the final connection
     checks, add the exact final metrics assertions:
     `assert_eq!(rt.ops(), vec![("rabbitmq".to_string(), "consume".to_string(),
     "success".to_string()), ("rabbitmq".to_string(), "consume".to_string(),
     "success".to_string())], "the stale tag records none; the redelivery and
     fresh marker record one success each"); assert!(rt.errors().is_empty(),
     ...);`
   Do not claim zero ack/nack calls from this test (redelivery, logs, and
   metrics do not prove it); task 1.4 owns that proof.

**Tests:**
- `stale_tag_after_broker_restart` (extended existing test): setup = fixture
  broker, durable queue with one message, consumer with
  `RecordingRuntimeObservability::new(true)`, log snapshot; action = hold
  envelope, restart broker, wait new generation, capture reconnected
  connection, reply `Ok` to held/redelivered/fresh envelopes (all three
  submissions asserted `Ok`), publish fresh marker, stop; assert = stale tag
  records no consume outcome (`rt.ops().is_empty()` after redelivery observed),
  stale-tag debug marker observed, redelivery carries
  `rabbitmq.redelivered=true`, fresh marker consumed on the same reconnected
  connection (`Arc::ptr_eq` + same generation), final `rt.ops()` is exactly two
  `("rabbitmq","consume","success")` entries, `rt.errors().is_empty()`, zero
  `PRECONDITION_FAILED`/`UNKNOWN_DELIVERY_TAG` since snapshot. Commands: local
  compile `cargo test -p camel-component-rabbitmq --no-run`; existence `cargo
  test -p camel-component-rabbitmq --test reconnect -- --list | grep -q
  stale_tag_after_broker_restart`; Docker runtime `RABBITMQ_ITEST=1 cargo test
  -p camel-component-rabbitmq --test reconnect stale_tag_after_broker_restart`
  (must run 1 test). Expected before edit: the existing test exists and runs 1
  test but lacks the new metrics/checked-reply assertions.

**Acceptance:**
- `cargo test -p camel-component-rabbitmq --no-run` exits 0.
- `cargo clippy -p camel-component-rabbitmq --all-targets -- -D warnings` exits 0.
- Existing reconnect tests (`stale_tag_after_broker_restart`,
  `redelivery_after_mid_flight_stop`,
  `generation_increments_after_broker_restart`,
  `channel_local_cancel_preserves_sibling_consumption`) compile unchanged with
  the delegating `start_consumer`; the extended test's filtered run matches 1
  test.
- Runtime execution deferred to a Docker-capable `RABBITMQ_ITEST=1` run.

- [x] 1.3

### Task 1.4: Add stale-failure case to the broker-free consumer unit test

**Files:**
- `crates/components/camel-rabbitmq/src/consumer/tests.rs` (modified)

**Steps:**
1. In the EXISTING `consume_outcome_tracks_applied_dispositions_only` test,
   after the existing `stale_acker` block (stale route `Ok`, generation
   `u64::MAX`, `RecordingAcker` already asserting zero acks/nacks), add a
   stale-failure run:
   - `let stale_failure_acker = RecordingAcker::default();`
   - `let exit = run_single_delivery(Box::new(stale_failure_acker.clone()),
     u64::MAX, Err(CamelError::ProcessorError("route failed".to_string())),
     &manager, &rt).await;`
   - `assert_eq!(exit, EngineExit::StreamEnded, "the stale failure run must
     end at stream exhaustion");`
   - `assert_eq!(stale_failure_acker.acks.load(Ordering::SeqCst), 0, "a stale
     failure tag must not ack");`
   - `assert_eq!(stale_failure_acker.nacks.load(Ordering::SeqCst), 0, "a stale
     failure tag must not nack");`
   Keep the existing end-of-test assertions that `recorder.ops()` is exactly the
   two applied outcomes (`success`, `failure`) and `recorder.errors()` is
   exactly `[("rabbitmq","e:rabbitmq:consume")]` — they prove the stale failure
   recorded no consume outcome and no error. The existing stale-success block
   already proves zero ack/nack for a stale success via `RecordingAcker`.

**Tests:**
- `consume_outcome_tracks_applied_dispositions_only` (extended existing test):
  setup = `test_manager()` (generation 0),
  `RecordingRuntimeObservability::new(true)`, `RecordingAcker` handles; action =
  existing success, failure, stale-success, failing-acker runs plus a new
  stale-failure run with stale generation `u64::MAX` and route `Err`; assert =
  stale-failure run ends `EngineExit::StreamEnded` with zero acks and zero nacks,
  and the final exact ops/errors lists are unchanged (two ops, one error).
  Command: `cargo test -p camel-component-rabbitmq --lib
  consume_outcome_tracks_applied_dispositions_only` (must run 1 matched test).
  Expected before edit: the test exists and runs 1 test but has no stale-failure
  run.

**Acceptance:**
- `cargo test -p camel-component-rabbitmq --lib consume_outcome_tracks_applied_dispositions_only`
  runs 1 passing test.
- `cargo test -p camel-component-rabbitmq --lib` exits 0 (existing consumer
  tests unchanged).
- `cargo clippy -p camel-component-rabbitmq --all-targets -- -D warnings` exits 0.

- [x] 1.4

### Task 1.5: Document confirm-timeout uncertainty and stale-tag outcome rule

**Files:**
- `crates/components/camel-rabbitmq/CONTEXT.md` (modified)
- `crates/components/camel-rabbitmq/README.md` (modified)

**Steps:**
1. In `CONTEXT.md`, REWRITE the existing "Confirms always on" bullet text
   (currently: "Every producer channel is confirm-enabled once. A publish awaits
   the broker confirm, bounded by `confirmTimeout` (default 5000 ms). A confirm
   timeout invalidates the cached channel because its confirm accounting is then
   uncertain. A `mandatory` publish runs on its own dedicated channel, so a FIFO
   `basic.return` cannot pair with another publish's confirm.") rather than
   appending a contradicting paragraph: confirms always on; every publish awaits
   the broker confirm bounded by `confirmTimeout` (default 5000 ms); a confirm
   timeout after `basic_publish` leaves delivery unknown (the publish was
   written; the message may be absent, present once, or duplicated); the
   component does not retry a publish (the route owns retry and idempotency);
   cleanup differs by lane — cached InOnly invalidates the cache entry and
   attempts a best-effort close bounded by 1 s (next publish uses a fresh
   channel); mandatory InOnly (`mandatory=true`) runs each publish on its own
   dedicated channel, so a FIFO `basic.return` cannot pair with another
   publish's confirm, and gets the same best-effort 1 s close after its verdict
   or timeout; mandatory InOut still shares the InOut reply session (only
   mandatory InOnly gets a dedicated channel), and the InOut shared reply lane
   retires its confirm accounting on timeout without an explicit channel close
   (next request uses a fresh reply session); an InOut lane-admission timeout
   happens before `basic_publish`, returns before the retirement guard is
   armed, does not invalidate or retire the lane, and means not sent, while a
   post-publish confirm timeout means delivery unknown (both surface as
   `ConfirmTimeout`).
2. In `CONTEXT.md`, add to the "Delivery and disposition" stale-tag paragraph:
   a dropped pre-reconnect tag sends no ack or nack and records no consume
   operation outcome.
3. In `README.md`, add a `## Confirm timeout and delivery uncertainty` section
   immediately after `## Delivery semantics` (before `## Auto-declare
   divergence`) covering: confirms always on; success semantics distinguish
   InOnly from InOut — an InOnly publish succeeds only when the broker confirm
   verdict is observed (`Ack(None)`, S1), while an InOut request's confirm is
   S1 and success additionally requires the correlated reply within
   `replyTimeout` (a reply timeout leaves only the reply unknown; the request
   is confirmed) — and `Nack`/`mandatory` `basic.return` are explicit negative
   verdicts; a confirm timeout after `basic_publish` does not prove nondelivery
   and leaves delivery unknown (absent, once, or duplicated); no component
   retry, route owns retry and idempotency; cleanup differs by lane — cached
   InOnly invalidation + best-effort 1 s close + fresh channel next; mandatory
   InOnly dedicated channel (only mandatory InOnly gets a dedicated channel;
   mandatory InOut still shares the reply session) best-effort 1 s close;
   InOut lane retirement without explicit close, admission timeout before
   `basic_publish` = not sent and lane not retired, post-publish timeout =
   unknown and lane retired; the 1 s close is best-effort, not a guarantee.
4. In `README.md` `## Delivery semantics`, after the sentence about a
   pre-reconnect tag being dropped, add: a dropped pre-reconnect stale tag
   sends no ack or nack and records no consume operation outcome.
5. In `README.md` `## Bounds`, add one sentence pointing to the new section,
   qualified: a confirm timeout after `basic_publish` leaves delivery unknown
   (see [Confirm timeout and delivery
   uncertainty](#confirm-timeout-and-delivery-uncertainty)); a lane-admission
   timeout before `basic_publish` means not sent.
6. Keep the existing defaults in the README options table unchanged
   (`confirmTimeout` 5000, `mandatory` false, `requeueOnFailure` false,
   `autoDeclare` false).

**Tests:** none authored (documentation task); verify by reading the diff and
`cargo fmt --check --all` (unaffected).

**Acceptance:**
- `CONTEXT.md` and `README.md` contain the rule per lane and the stale-tag
  no-outcome sentence (both files); no other file modified.
- No default table row changes.

- [x] 1.5

### Task 1.6: Closing gate verification

**Files:**
- none (verification only; no file edits)

**Steps:**
1. From the worktree (`/home/shared/rust-camel-worktrees/rabbitmq-completion-slice`),
   with `CARGO_TARGET_DIR=/home/shared/tmp/rabbitmq-completion-slice/target`
   and `TMPDIR=/home/shared/tmp`, run each mission gate in sequence and record
   its exit code:
   `cargo test -p camel-component-rabbitmq --lib`,
   `cargo test -p camel-component-rabbitmq --no-run`,
   `cargo clippy -p camel-component-rabbitmq --all-targets -- -D warnings`,
   `cargo fmt --check --all`,
   `cargo build --workspace`,
   `cargo test --workspace --lib`,
   `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`,
   `openspec validate rabbitmq-completion-semantics --type change --json`.
   For each filtered check run in tasks 1.1–1.4, confirm matched tests ≥ 1
   (not `0 tests run`).
2. Run `bash scripts/gates-local.sh` in the foreground (large timeout) or as a
   transient `systemd-run --user --unit=gates-rabbitmq-completion-slice --collect`
   unit polled to completion in the same turn; never `nohup`/detached. Require
   exit 0; enumerate N/A gates, the `camel-component-rabbitmq` local lane and
   the declared/deferred `docker` lane row.
3. Verify scope with `git diff --name-only --no-renames $(git merge-base HEAD
   main)` plus `git ls-files --others --exclude-standard`: every path must start
   with `crates/components/camel-rabbitmq/` or
   `openspec/changes/rabbitmq-completion-semantics/`; revert anything else.
4. Record `integration-verification-deferred-to-CI` for the Docker-backed tests
   (runtime requires a Docker-capable `RABBITMQ_ITEST=1` run; compile is not
   runtime evidence).

**Tests:** none authored (verification task).

**Acceptance:**
- Every gate command above exits 0.
- `scripts/gates-local.sh` exits 0 with the `camel-component-rabbitmq` local
  lane passing; N/A and docker-deferred rows enumerated in the park report.
- No out-of-scope file in the change diff.
- No file changes are made by this task.

- [x] 1.6
