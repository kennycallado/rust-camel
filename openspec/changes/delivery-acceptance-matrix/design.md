# Design: delivery-acceptance-matrix

## Approach

Reuse [test_broker.rs][MB]. Synchronize through packets/channels; bound joins;
timeouts detect failure only. Covered: scoped evidence. Gap: incomplete
evidence/capability. N/A: outside contract. Docker evidence is compile-only
here; live verification deferred (`RABBITMQ_ITEST`; no CI job).

## Affected crates

- `camel-component-mqtt`: cfg(test) acceptance tests/harness.
- `camel-component-rabbitmq`: local tests.

## Architecture boundaries

Components only. ADR-0027: MQTT 3.1.1, per-endpoint connections.
ADR-0066: operation outcomes differ from delivery-state metrics.
No production behavior/API/dependency changes; `skip_specs: true` preserves canon.

## Design probes

Baseline `bcaaec26f`: MQTT 92 unit/four integration tests passed; RabbitMQ 125
units passed/all targets compiled. Formatting and 56 lane-harness cases passed.
Logs: `/home/shared/tmp/delivery-acceptance-matrix-baseline-*.log`;
`/home/shared/tmp/delivery-acceptance-matrix/probe-{mqtt,rabbitmq}.log`.
Commits `b9d431851`, `bb5f6cc4d`, `72948b8fa` establish drain/confirmation,
not persistence. MQTT readiness precedes CONNACK; held routes lack cancellation
selection; reconnect loops lack exhaustion. These remain `rc-h06p3` gaps.

## New acceptance evidence

Session scripts record packets per connection, gate recovery, half-close, and
replay DUP/session-present messages. Test backoff is zero.

MQTT additions stay cfg(test) in [consumer.rs][MC], [producer.rs][MP],
and [test_broker.rs][MB]. New executable test contracts:

1. `consumer_recovers_after_startup_broker_unavailable`: reject first CONNECT
   before CONNACK; observe zero deliveries; release recovery gate; complete
   CONNACK/SUBACK and send packet 1. Assert one delivery, PUBACK `[1]`, bounded
   cancellation/join, and broker health. Not a readiness guarantee.
2. `held_pipeline_disconnect_returns_route_error_without_puback`: dispatch packet
   1 to held route; half-close broker writes; then return `"held-route-failure"`.
   Assert the same route error and no PUBACK through EOF.
3. `persistent_session_redelivers_after_connection_loss`: stable client ID,
   `clean_session=false`; after dispatch, fully close session zero and stop
   reading it; only then complete held route one `Ok()`. Replay packet 1 only
   after session-present CONNACK and DUP; complete route two `Ok()`. Assert same
   client ID, no resubscribe, duplicate/packet-ID headers, no recorded
   session-zero PUBACK, and session-one PUBACK `[1]` exactly once after second
   success. The first route may write its late ACK into the closed socket; it is
   not replayed. Scripted replay is not crash durability.
4. `last_owner_drop_fails_pending_confirmed_publishes`: withhold PUBACK for four
   broker-observed calls, then drop last driver owner while call futures remain
   live. Assert all fail with `mqtt producer: publish not confirmed: event loop
   dropped notice sender` before long confirmation deadlines; none succeeds.
5. `repeated_bursts_restore_admission`: gate broker ACKs in three waves of 20
   calls. Observe exactly 16 admitted, zero permits and four blocked callers
   before releasing each wave. Assert 20/40/60 distinct broker-observed topics,
   successful calls, 16 restored permits per wave, final witness success (61).
   This is bounded repeated load, not a benchmark.
6. RabbitMQ [producer/tests.rs][RP]:
   `disconnected_publish_records_single_failure_outcome` calls disconnected
   producer once. Assert error, one `rabbitmq/publish/failure` operation and
   one `e:rabbitmq:publish` error.
7. RabbitMQ [consumer/tests.rs][RC]:
   `consume_outcome_tracks_applied_dispositions_only` routes matching-generation
   success/failure plus stale-generation and acker-error deliveries. Assert one
   applied ACK, one applied NACK, one consume success/failure operation each
   and one `e:rabbitmq:consume` error; stale/failed dispositions emit no outcome.

Reuse existing QoS1/PUBACK and QoS2/PUBCOMP withheld-confirmation tests.

## Acceptance matrix

Linked names are exact test search keys.

| Scenario | MQTT | RabbitMQ |
|---|---|---|
| Broker disconnected at startup | Gap — M-confirm; [saturated_offline_two_waves_bound_admission][MP], new [consumer_recovers_after_startup_broker_unavailable][MC]. Readiness remains `rc-h06p3`. | Covered — R-ready, [consumer_not_ready_until_connected][RR]. Docker-gated; compile-only here, not run in CI. |
| Disconnect during processing | Gap — M-drain; new [held_pipeline_disconnect_returns_route_error_without_puback][MC]; [broker_drop_fails_pending_publishes_releases_permits][MP]. Held-route cancellation remains `rc-h06p3`. | Covered — R-tags, [stale_tag_after_broker_restart][RX]. Docker-gated; compile-only here, not run in CI. |
| Uncertain publication confirmation | Covered — M-confirm/M-wait; [confirmed_qos1_withheld_puback_times_out][MP], [confirmed_qos2_withheld_pubcomp_times_out][MP]. Timeout does not prove nondelivery. | Covered — R-confirm, [confirm_timeout_fails_exchange][RF]. Docker-gated, not run in CI; timeout does not prove nondelivery. |
| Redelivery after process/broker crash | Gap — M-drain; new [persistent_session_redelivers_after_connection_loss][MC] proves scripted replay only. Crash durability remains `rc-h06p3`. | Gap — R-tags; [stale_tag_after_broker_restart][RX], [redelivery_after_mid_flight_stop][RX]. Docker-gated, not run in CI; abrupt-crash durability remains `rc-h06p3`. |
| Shutdown with pending messages | Gap — M-wait; new [last_owner_drop_fails_pending_confirmed_publishes][MP]. Pending-route cancellation remains `rc-h06p3`. | Covered — R-ack, [consumer_stop_joins_loop][RC]; bounded abandonment, not graceful delivery. |
| Sustained bursts/backpressure | Gap — M-drain/M-wait; [manual_ack_drains_more_than_ten_inflight][MC], new [repeated_bursts_restore_admission][MP]. Bounded waves, not sustained benchmark. | Gap — R-ack; [concurrent_consumers_register_on_queue][RD] covers competition/prefetch. Docker-gated, not run in CI; sustained load remains `rc-h06p3`. |
| Multiple instances/leadership change | N/A — no leader election; MQTT 3.1.1 shared subscriptions/broker leadership are outside contract (ADR-0027). | N/A — broker-owned HA/leadership; [concurrent_consumers_register_on_queue][RD] proves competition, not election. Docker-gated; compile-only here, not run in CI. |
| Reconnect limits/recovery | Gap — M-confirm; new [consumer_recovers_after_startup_broker_unavailable][MC] proves recovery; retry exhaustion remains `rc-h06p3`. | Covered — R-connect, [retry_policy_bounds_connect_attempts][RT]; R-tags, [stale_tag_after_broker_restart][RX], [redelivery_after_mid_flight_stop][RX] (Docker-gated, not run in CI). |
| Pending/confirmed metrics | Gap — U-ops is a canonical requirement, not evidence of MQTT emission. Current MQTT error signals do not expose operations or pending/confirmed metrics; `rc-h06p3`. | Gap — R-metrics/U-ops; [publish_outcome_mapping][RP], new [disconnected_publish_records_single_failure_outcome][RP], [consume_outcome_tracks_applied_dispositions_only][RC] prove existing outcomes, not pending/confirmed gauges; `rc-h06p3`. |

[MC]: ../../../crates/components/camel-mqtt/src/consumer.rs
[MP]: ../../../crates/components/camel-mqtt/src/producer.rs
[MB]: ../../../crates/components/camel-mqtt/src/test_broker.rs
[RP]: ../../../crates/components/camel-rabbitmq/src/producer/tests.rs
[RC]: ../../../crates/components/camel-rabbitmq/src/consumer/tests.rs
[RR]: ../../../crates/components/camel-rabbitmq/tests/consumer_readiness.rs
[RX]: ../../../crates/components/camel-rabbitmq/tests/reconnect.rs
[RF]: ../../../crates/components/camel-rabbitmq/tests/publisher_confirms.rs
[RD]: ../../../crates/components/camel-rabbitmq/tests/consume_delivery.rs
[RT]: ../../../crates/components/camel-rabbitmq/src/connection/tests.rs

### Canonical evidence keys

- [M-drain, M-confirm, M-wait](../../specs/mqtt/spec.md):
  “MQTT manual-ack drain progress”, “MQTT producer optional publish confirmation”,
  “MQTT producer confirmation bounded wait”.
- [R-ready, R-ack, R-tags, R-confirm, R-connect, R-metrics](../../specs/rabbitmq-component/spec.md):
  “Consumer start readiness and failure”, “Consumer acknowledges only after route
  completion”, “Reconnect safety for delivery tags”, “Publisher confirms are always
  enabled”, “Connection management”, “Metrics emission”.
- [U-ops](../../specs/component-metrics-emission/spec.md):
  “Uniform component operations family”.

## Alternatives considered

Broker-crash durability needs infrastructure. Production changes/metrics belong
to `rc-h06p3`, not this acceptance audit.
