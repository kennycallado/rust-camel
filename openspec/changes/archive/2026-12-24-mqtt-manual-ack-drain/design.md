# Design: mqtt-manual-ack-drain

bd: rc-fas4x. Single phase. Affected crate: `camel-component-mqtt` only.

## Probe: deadlock mechanism (verified against rumqttc-v4-next 0.34.0 source)

Dependency: `rumqttc = { package = "rumqttc-v4-next", version = "0.34" }`
(fork of rumqttc; source read at
`~/.cargo/registry/src/.../rumqttc-v4-next-0.34.0`).

Facts:

1. `AsyncClient::builder(opts).capacity(10).build()` creates TWO bounded
   request channels of capacity 10 — `requests` (publishes) and
   `control_requests` (subscribe, ack, disconnect; see
   `client.rs:491-499`, `RequestSender::WithNotice`).
2. `client.ack(&publish)` → `prepare_ack` (QoS1→PubAck, QoS2→PubRec,
   QoS0→None) → `manual_ack` → `send_request_async` → `tx.send_async(..).await`
   (`client.rs:1108-1113, 1082-1085, 668-686`). On a full bounded channel the
   await parks.
3. `EventLoop::select()` (`eventloop.rs:1064-1180`) first returns any buffered
   `state.events` (publishes decoded by an earlier network read batch) — the
   request-drain phase (`handle_ready_requests`, biased select over
   `control_requests_rx`) is only reached when the event buffer is empty.

The consumer loop (`consumer.rs:250-314`) is a single task: it alternates
`eventloop.poll()` with inline `client.ack(&publish).await`. A broker-side
burst (fake broker sending 25 publishes, real broker with window 20) fills
`state.events`; every subsequent `poll()` returns a buffered publish from the
fast path, so the control channel is never drained. Each processed message
enqueues one ack: after 10, the 11th `client.ack().await` parks forever — and
it parks inside the only task that could call `poll()`. Nothing drains,
nothing polls: deadlock at exactly 11 processed messages.

Why the 10-window case completes: with inflight 10 the broker stops sending
after 10 unacked publishes, the event buffer depletes, the next `poll()`
reaches the request-drain phase, acks flush, the window reopens — steady
progress. This reproduces the reported 11/100 (window 20) vs 100/100
(window 10) exactly.

## Decision: unbounded request channel (smallest correct fix)

`AsyncClient::builder(mqtt_opts).capacity(10)` →
`AsyncClient::builder(mqtt_opts).unbounded()` in
`crates/components/camel-mqtt/src/consumer.rs:241`.

Deadlock-freedom argument: with unbounded channels `send_async` is always
ready, so the poll task never parks on ack enqueue. The loop keeps polling;
when `state.events` empties, `EventLoop::select()` reaches the request-drain
phase and flushes queued acks to the broker, which reopens its inflight
window. Pre-fix, the 11th enqueue parks when ≥11 ack-requiring publishes
reach the consumer without an intervening drain — the pre-fix failure is a
bounded request-channel stall, not a function of the broker window size
alone.

Memory: BOTH client queues (`requests` and `control_requests`) become
unbounded. Buildup is governed by the network read-batch size and the
control-drain cadence: acks are enqueued only for publishes already decoded
into the event buffer, but the broker window is NOT the sole bound — a burst
the read batch delivers in one go scales the queue with the batch, and
subscription requests also accrue inline, scaling with the configured filter
count. Each entry is a small enum value; the amounts are bounded by decode
and dispatch cadence, not by an explicit cap. Accepted as risk budget: the
bounded-channel alternative deadlocks, and dispatch is sequential (one ack
per completed pipeline call).

Alternatives evaluated:

- **Larger bounded capacity (e.g. 1000)** — moves the cliff instead of
  removing it; any capacity is reachable with a big enough window/burst.
  Rejected.
- **Decoupled poll task + dispatch task** — fixes the starvation structurally
  but restructures the reconnect loop, shutdown/cancellation, ready
  signaling, and error propagation (all currently single-task). Not the
  smallest correct change. Rejected for this slice.
- **`try_manual_ack` + own ack queue** — no safe bounded retry exists: a
  retry loop parks the poll task again, and a bounded side queue re-creates
  the circular wait (our queue full → consumer parked → poll stopped →
  control channel never drained). Rejected.
- `try_manual_ack` with drop-on-full is a protocol violation (unacked QoS1
  messages). Never an option.

`RequestChannelCapacity::Unbounded` is a first-class builder option
(documented, used by rumqttc's own tests). Auto mode is unaffected: the
state machine generates the acks internally (no client-channel involvement)
and they DO reach the wire — one PUBACK per received QoS 1 packet id; the
consumer still uses fire-and-forget `send()` for the NoAck decision.

## Semantics preserved (contract)

- Ack only after `ctx.send_and_wait` succeeds (at-least-once; no ack before
  delivery) — unchanged code path. The guarantee is enqueue-after-success,
  not guaranteed wire delivery: delivery completes when the client flushes
  to the connection. Packet mapping per received QoS: QoS 1 → PUBACK, QoS 2
  → PUBREC (via `prepare_ack`), QoS 0 → never acked. The rule scopes to
  publishes dispatched to the pipeline; the client's existing QoS 2
  duplicate handling (resend PUBREC without redispatching,
  `state.rs:1011,1151-1163`) is untouched.
- Pipeline failure returns `Err` before acking: the connection closes; the
  broker redelivers only if the session is retained (not proven by this
  fixture) — unchanged.
- Ack ordering: single producer task + FIFO channel — unchanged.
- Metrics (`b-prime:mqtt:ack-failed`, `b-prime:mqtt:pipeline-failed`) and
  error logging — unchanged.
- Shutdown: `cancel_token` breaks the loop before the client is dropped —
  unchanged; unbounded channels are dropped with the client/eventloop (queued
  acks may be dropped on failure/cancellation before another poll flushes
  them; this is today's close-for-redelivery contract).
- `clean_session=false` + QoS≥1 validation for manual mode — unchanged.

## Test seam (real client/eventloop, no live broker)

Inline `#[cfg(test)]` suite in `consumer.rs` (private `run_consumer_loop` is
the unit under test — the exact deadlock path):

- **Fake MQTT 3.1.1 broker** in-test via `tokio::net::TcpListener` on
  `127.0.0.1:0` (listener held for the test duration — no free-port TOCTOU;
  no free-port probe vocabulary). Broker decodes client packets with the
  public `rumqttc::mqttbytes::v4::Packet::read` and encodes server packets
  (`ConnAck::new(Success, false).write`, `SubAck`, `Publish` with pkid,
  `.write`) into the socket.
- Broker script: read CONNECT → write CONNACK(session_present=false); read
  SUBSCRIBE → write ONE contiguous buffer containing the SUBACK followed by
  all N publish packets, flushed with a single `write_all`, and only then
  start reading PUBACKs. **Batching precondition**: with the consumer's
  defaults (`read_batch_size` 0 = adaptive, `inflight` 100,
  `max_request_batch` 0), `effective_read_batch_size` = max(1, 50, 8) = 50,
  capped at 16 while requests are pending; the batched reader keeps reading
  with `now_or_never` while bytes are buffered (`framed.rs:105-134` stops at
  the batch limit or when the next packet is not ready). One `write_all`
  does not guarantee one client read batch — that is why the shipped tests
  stay batching-independent. The shipped regression asserts the post-fix
  drain guarantee. The pre-fix baseline is RED evidence captured once and is
  NOT shipped as an assertion: 11 messages dispatched, acks 1–10 queued in
  `control_requests`, 0 PUBACKs on the wire, the 11th enqueue parked, and
  the bounded timeout fires. If a baseline run does not stall, record the
  observed dispatched and wire counts and rerun, at most 3 runs in total;
  if it never stalls, report that — it does not block. Failure test: the
  broker observes the PUBACKs for packet ids 1 and 2 on the wire before
  sending the third publish, so wire-delivery, enqueue, and redelivery are
  separated (no race between queued acks and the injected failure).
  Stated coverage of the failure fixture: the injected `Err` is returned,
  no wire PUBACK for pkid 3, and the connection closed. Enqueue-after-
  success itself is a structural property of the unchanged code path
  (`consumer.rs:281-283`: `send_and_wait` then `client.ack().await` in the
  same poll arm of the only polling task), verified by code review — a
  hold/release negative-window fixture would prove nothing, because while
  the pipeline holds a message nothing polls and no queued ack can reach
  the wire early or late, so it would pass for both orderings. No
  hold/release fixture is added.
- Pipeline mock: `ConsumerContext::new(tx, cancel, route)` + receiver task
  replying `Ok(exchange)` on the envelope's `reply_tx` (success case) or
  `Err(..)` on the k-th message (failure case).
- `run_consumer_loop` is started on the real tokio runtime with the real
  client/eventloop; the test cancels the token after assertions.
- Determinism: every await in test code is wrapped in `tokio::time::timeout`
  (bounded waits; `lint-test-sleep`/`lint-unbounded-wait` clean, ratchet must
  not increase). No sleeps, no free-port probes.
- Regression matrix:
  1. `manual ack >10 inflight drains`: one coalesced burst of N=25 QoS 1
     publishes (pkid 1..=25); assert all 25 reach the pipeline and the
     observed PUBACK sequence is exactly pkid 1..=25 in order, then cancel.
     Pre-fix behavior (RED baseline, captured once, not a shipped
     assertion): 11 messages dispatched, acks 1–10 queued in
     `control_requests`, 0 PUBACKs on the wire, the 11th enqueue parked,
     the bounded timeout fires.
  2. `pipeline failure closes without ack`: broker observes PUBACK 1 and 2,
     sends publish 3, pipeline fails it; assert `run_consumer_loop` returns
     the injected error, no wire PUBACK for pkid 3, and the connection
     closed. Enqueue-after-success is guaranteed structurally by the
     unchanged `consumer.rs:281-283` code path (code review), not by this
     fixture (see the test-seam note above for why a hold/release fixture
     is unsound).
  3. `auto mode unchanged`: N=25 QoS 1 publishes, auto ack; assert all 25
     delivered to the pipeline and exactly one PUBACK per packet id 1..=25
     observed (state-machine acks).

## Spec canon decision: DELTA (not skip_specs)

`openspec/specs/mqtt/spec.md` currently pins only configuration-unit
behavior. The manual-ack drain progress is component behavior worth canon:
one new requirement ("MQTT manual-ack drain progress") with the three
scenarios above, added via delta `specs/mqtt/spec.md` in the change. Reason
to keep a delta: the behavior is user-visible, was broken, and the
regression suite is its enforcement.

## Mirror items (docs/** blocked for this mission)

Master should mirror after merge: docs/ CONTEXT entry for
`ackMode=manual` noting the request channel is unbounded and acks drain at
poll cadence; release-note line "fix(mqtt): manual ack no longer blocks with
>10 inflight messages (rc-fas4x)". No ADR: no architectural decision beyond
an upstream-library channel capacity choice, recorded here.

## Size check (e_opus rules)

One crate, one layer (component exec), 1 new requirement / 3 scenarios,
0 new load-time rejections, no DB/driver/broker semantics beyond the
in-repo probe above (rumqttc source read; probe log = this document). No
split needed.
