# Design: rabbitmq-completion-semantics

## Probe (gap evidence, main at `6498d6451`)

- **Contract canon.** `openspec/specs/delivery-completion-semantics/spec.md`:
  `RabbitMQ producer completion semantics` (confirm verdict `Ack(None)` within
  `confirmTimeout`, timeout or nack fails the exchange, cached timeout
  invalidates and closes best-effort ≤1 s, dedicated mandatory channel closes
  ≤1 s, InOut lane admission timeout = not sent vs post-publish timeout =
  unknown, no route-level retry); `RabbitMQ consumer settlement semantics`
  (`send_and_wait` then `basic_ack`, stale generation dropped with no
  disposition and no consume outcome, `ChannelClosed` abandoned);
  `Failure uncertainty and duplicate contract`; `Timeouts cancellation and
  shutdown contract`; `Backend capability matrix`; `Observability` scenario
  `Defaults are unchanged by the contract`.
  `openspec/specs/rabbitmq-component/spec.md` already states the confirm-timeout
  behavior and "a confirm timeout after basic_publish leaves delivery unknown".
- **Producer source.** `src/producer.rs`: `deliver` awaits `confirm` under
  `config.confirm_timeout` (line 365); on timeout it invalidates the cached
  channel, runs `channel.close` under `CHANNEL_CLOSE_BOUND` (1 s, line 382), and
  returns `RabbitError::ConfirmTimeout`; a dedicated `mandatory` lease is closed
  in `publish` under `CHANNEL_CLOSE_BOUND` (line 312); `publish_in_out` maps
  lane-admission timeout to `ConfirmTimeout` with zero `basic_publish` and a
  post-publish confirm timeout to `ConfirmTimeout` with delivery unknown; no
  retry exists. Metrics: `record_publish` observes `publish` success/failure.
- **Producer tests existing.** `tests/publisher_confirms.rs`:
  `confirm_success_fast_path`, `confirm_timeout_fails_exchange` (bounded error
  naming target; broker paused during publish), `concurrent_confirm_timeouts_complete_within_bound`,
  `unroutable_mandatory_fails`, `mandatory_off_drops_silently`. Unit:
  `build_properties_*`, `producer_uses_config_target`,
  `publish_disconnected_fails_bounded`,
  `disconnected_publish_records_single_failure_outcome`,
  `confirm_error_names_target` (nack only), `publish_outcome_mapping`,
  `concurrent_mandatory_returns_are_isolated` (docker-gated).
  **Gaps:** no test proves a timed-out publish can still be delivered (unknown,
  not not-delivered); no test proves the cached channel is invalidated and the
  next publish succeeds on a fresh channel after a timeout; no unit test pins
  the contract defaults; no unit test pins the `ConfirmTimeout` error shape.
- **Consumer source.** `src/consumer.rs` `run_loop`: dispatch with
  `send_and_wait`; stale generation check (`current_generation == generation`)
  drops the disposition with debug marker "rabbitmq dropping stale delivery tag
  after reconnect"; `record_consume` is called only on
  `DispositionApplied::Applied`; `ChannelClosed` returns `RouteTransportLoss`
  with no disposition.
- **Consumer tests existing.** `tests/reconnect.rs`
  `stale_tag_after_broker_restart` proves stale ack dropped, redelivery with
  `rabbitmq.redelivered=true`, fresh consumption on the same reconnected
  connection, and no AMQP protocol error — but uses `NoopRuntimeObservability`
  (no metrics assertion). Unit `src/consumer/tests.rs`
  `apply_disposition_stale_generation_drops` and
  `consume_outcome_tracks_applied_dispositions_only` cover stale ack/nack
  suppression and outcome gating indirectly. **Gaps:** no broker acceptance
  test asserts the stale delivery records no consume outcome while the fresh
  redelivery records exactly one; no focused unit test names the stale-tag
  ack-ordering scenario against a recording observer.
- **Documentation gaps.** `CONTEXT.md` "Confirms always on" says only "A confirm
  timeout invalidates the cached channel because its confirm accounting is then
  uncertain"; `README.md` `confirmTimeout` and "Bounds" do not state delivery
  unknown / no retry / fresh channel / InOut distinction. "Delivery and
  disposition" does not state that a dropped stale tag records no consume
  outcome.
- **Harness facts.** `tests/common/mod.rs`: `RabbitFixture::{pause,unpause,restart,declare_queue}`
  with `RABBITMQ_ITEST` gate (unset prints notice; set without docker panics
  `infra-unavailable`), `log_capture()`, `nanos()`. `publisher_confirms.rs`
  already uses `docker pause` with a warmup publish so the socket holds the
  publish write while the confirm never arrives; `reconnect.rs` already has
  `RECONNECT_TESTS` serialization lock, `start_consumer`, `publish`,
  `wait_for_newer_generation`, `live_connection`, `answer_ok`.

## Approach

Test and documentation only; no production semantics change (production
modules unchanged; edits are `tests/**`, in-file `#[cfg(test)]` test modules,
and crate docs). Observation window for the unknown-delivery
proof: `docker pause` freezes the broker while the publish frame is written to
the socket; after `confirmTimeout` elapses the component fails the exchange and
issues the bounded close; `docker unpause` lets the broker process the queued
publish frame (routed to the queue) before the queued channel close, so the
timed-out payload is observable on the queue. That is the executable proof that
confirmTimeout expiry does not prove nondelivery.

### Exact new tests

`tests/publisher_confirms.rs` (docker-gated via `require_fixture()`, plus a
bounded `wait_for_message` helper mirroring `consume_delivery.rs`):
- `confirm_timeout_leaves_delivery_unknown`: attach
  `RecordingRuntimeObservability::new(true)` to the producer; warmup publish
  (Ok) and drain `warmup` from the queue with `basic_get(no_ack=true)`;
  `fx.pause()`; publish body `stalled` with `confirmTimeout=1000`; assert the
  error is `CamelError::ProcessorError` whose message contains the exact
  `ConfirmTimeout` text `rabbitmq publish confirm timed out awaiting the broker
  confirm for exchange '' routing key '{queue}'` (the default exchange renders
  as the empty string; assert the quoted target, not just the label); elapsed
  in `[900 ms, 3500 ms]` (`confirmTimeout` + `CHANNEL_CLOSE_BOUND` + slack);
  `rt.ops() == [("rabbitmq","publish","success"),
  ("rabbitmq","publish","failure")]` (warmup success then the one recorded
  failure) and `rt.errors() == [("rabbitmq","e:rabbitmq:publish")]`; `fx.unpause()`;
  bounded poll `basic_get` until the `stalled` payload appears → one routed copy
  is observed despite the timeout, so expiry did not establish nondelivery;
  assert `rt.ops()` is unchanged. The test reports one observed routed copy and
  one recorded failure; no-retry remains a source-inspected contract
  (`deliver`/`publish` have no retry loop), not inferred from telemetry or from
  an empty `basic_get`.

`src/producer/tests.rs`, docker-gated via `crate::connection::docker_fixture`
(in-crate so the private cache/status seam is readable; a plain external test
would pass even without invalidation because `ensure_channel` replaces a
non-connected cached channel):
- `confirm_timeout_invalidates_cache_before_unpause_and_next_publish_uses_same_connection`:
  build a real `RabbitProducer` over the fixture URL (`RabbitEndpointConfig`
  `rabbitmq:default?queue={queue}&confirmTimeout=1000`, manager with
  `rabbitmq_reconnect_default`); warmup publish → `Ok` and drain `warmup` from
  the queue; read `lock_cache(&producer.channel)` → `Some((original_channel,
  generation))` and record `original_id = original_channel.id()`; `fx.pause()`;
  publish `timed-out` → `Err` containing the confirm-timeout text; BEFORE
  unpause assert `lock_cache(&producer.channel).is_none()` and
  `original_channel.status().closing()` (close attempt in progress/not
  connected); `fx.unpause()`; publish `after-timeout` → `Ok` within a bound
  that accommodates `PRODUCER_OPEN_BOUND`; assert the cache now holds
  `Some((fresh, fresh_generation))` with `fresh.id() != original_id`,
  `fresh_generation == generation`, and `manager.current_generation() ==
  generation` (fresh confirm channel on the same connection, no reconnect);
  bounded `basic_get` observes `after-timeout`.

`tests/reconnect.rs` (docker-gated, `RECONNECT_TESTS` lock):
- `stale_tag_ack_drop_records_no_consume_outcome`: `start_consumer_with_rt`
  with `RecordingRuntimeObservability::new(true)` (existing `start_consumer`
  delegates with `NoopRuntimeObservability`); publish `stale-ack-order`; hold
  envelope; `fx.restart()`; `wait_for_newer_generation`; capture the
  reconnected `(connection, generation)` via `live_connection`; answer the held
  envelope `Ok` and assert the reply submission is `Ok`; receive the
  redelivered envelope, assert payload and `rabbitmq.redelivered=true`; assert
  `rt.ops().is_empty()` at this point (the stale tag recorded no consume
  outcome) and the stale-tag debug marker count `>= 1` since the log snapshot;
  answer the redelivered envelope `Ok` with reply submission asserted `Ok`;
  publish a fresh marker on a new fixture channel and receive it on the same
  consumer, assert payload, answer `Ok` with reply submission asserted `Ok`
  (all three reply submissions — held, redelivered, fresh — asserted `Ok`);
  stop the consumer; capture `live_connection` again and assert
  `Arc::ptr_eq` with the reconnected connection and the same generation;
  assert final exact metrics `rt.ops() ==
  [("rabbitmq","consume","success"), ("rabbitmq","consume","success")]` and
  `rt.errors().is_empty()`; assert zero
  `PRECONDITION_FAILED`/`UNKNOWN_DELIVERY_TAG` since snapshot.

Unit tests (broker-free, run by `--lib`):
- `src/producer/tests.rs`: `completion_contract_defaults_unchanged` (parse
  `rabbitmq:default?queue=q`: `confirm_timeout == 5000 ms`, `mandatory == false`,
  `persistent == true`, `requeue_on_failure == false`, `auto_declare == false`,
  `prefetch == 10`, `concurrent_consumers == 1`, `reply_timeout == 30000 ms`);
  `confirm_timeout_error_names_target` (`confirm_timeout` target → message
  equals `rabbitmq publish confirm timed out awaiting the broker confirm for
  exchange 'orders.exchange' routing key 'rk-42'` and is wrapped as
  `CamelError::ProcessorError`).
- `src/consumer/tests.rs`:
  `stale_tag_ack_ordering_drops_disposition_and_records_no_consume_outcome`
  (`run_single_delivery` with stale generation `u64::MAX` and a
  `RecordingRuntimeObservability::new(true)`: a stale route `Ok` and a stale
  route `Err` each yield zero ack and zero nack calls, and `rt.ops()` and
  `rt.errors()` stay empty — the `RecordingAcker` is the proof of zero ack/nack
  calls, the broker restart test alone cannot prove it).

### Documentation edits

- `CONTEXT.md` "Confirms always on" and "Delivery and disposition": add the
  delivery-unknown rule on confirm timeout after `basic_publish`, no route-level
  retry, and the three distinct cleanup lanes — cached InOnly invalidates the
  cache entry and issues a best-effort 1 s close, the dedicated `mandatory=true`
  channel gets its own best-effort 1 s close, and the InOut shared reply lane
  retires its confirm accounting without an explicit close; lane-admission
  timeout before `basic_publish` is not sent while a post-publish timeout is
  unknown; a lane-admission timeout returns before the retirement guard is
  armed and does not invalidate or retire the lane, whereas cached InOnly
  invalidation and InOut post-publish retirement make the next publish use a
  fresh channel (fresh/channel-replaced scope limited to those two paths); a
  dropped stale tag records no consume outcome.
- `README.md`: new "Confirm timeout and delivery uncertainty" subsection after
  "Delivery semantics", plus a pointer in "Bounds", keeping the three cleanup
  lanes distinct.

### Runner and limitations (runtime deferred)

- All new broker tests are Docker-backed and gated by `RABBITMQ_ITEST=1`. The
  repo declares the docker lane in `AGENTS.md ## COMPONENT LANES`
  (`camel-component-rabbitmq | docker | cargo test -p camel-component-rabbitmq`)
  and has NO dedicated CI workflow for it today; this slice adds none. Runtime
  acceptance therefore requires an explicit Docker-capable run with
  `RABBITMQ_ITEST=1 cargo test -p camel-component-rabbitmq`. This mission is
  constrained to `cargo test -p camel-component-rabbitmq --no-run` (compile
  check, not runtime evidence; compile-only checks do not satisfy runtime
  acceptance) plus `--lib`; the park records
  `integration-verification-deferred-to-CI` honestly.
- Category distinctness for confirm-timeout cleanup (kept distinct in docs):
  cached InOnly invalidates its cache entry and issues a best-effort 1 s close
  (covered by the docker-gated cache-invalidation test); a dedicated
  `mandatory=true` channel is closed after its verdict/timeout with the same
  best-effort 1 s attempt; an InOut shared reply lane retires its confirm
  accounting on timeout without an explicit channel close.
- The dedicated `mandatory=true` channel confirm-timeout scenario is not
  acceptance-testable with the `docker pause` fixture because the dedicated
  channel is prepared inside the timed call (`PRODUCER_OPEN_BOUND` fires before
  `basic_publish`), and the existing
  `concurrent_mandatory_returns_are_isolated` test proves return isolation and
  routing, not timeout close. InOut post-publish confirm timeout requires the
  shared reply lane prepared before pausing; no deterministic fixture hook.
  Both remain source-inspected (`publish`/`publish_in_out`) and are recorded in
  the component docs; they are recorded as untested-by-fixture limitations.

`skip_specs: true`: the canonical `delivery-completion-semantics` and
`rabbitmq-component` specs already normatively define every behavior this
change tests and documents; no wording there is stale after tests/docs-only
work, and no normative intent is contradicted. Reason recorded in
`.openspec.yaml`.

## Affected crates

- `camel-component-rabbitmq`: `tests/publisher_confirms.rs`,
  `tests/reconnect.rs`, `src/producer/tests.rs`, `src/consumer/tests.rs`,
  `CONTEXT.md`, `README.md`. No production source change.

## Architecture boundaries

Component-local only. Uses the existing `RuntimeObservability` facade
(`RecordingRuntimeObservability` test support, ADR-0012/ADR-0066 signal
semantics), the existing Docker fixture harness (ADR-0069 bounded waits), and
the canonical completion stages (no runtime/DSL/API change). No data-plane or
control-plane boundary change.

## Alternatives considered

- **Assert "unknown" via a new classification API or header** — rejected: the
  contract introduces no runtime type (archived design, Architecture
  boundaries). The observable evidence is the broker payload after timeout plus
  the error variant/message.
- **Fake broker for producer confirm timeout** — rejected: the component uses
  lapin; the fixture's `docker pause` already exercises the exact confirm-wait
  path deterministically.
- **Edit `docs/src/components/rabbitmq.md`** — rejected: out of allowed scope;
  crate `README.md`/`CONTEXT.md` are the component docs in scope.
