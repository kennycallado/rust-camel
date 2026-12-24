# Design: mqtt-producer-puback-wait

## Probe (rumqttc-v4-next 0.34.0 acknowledgment mechanism)

Read `producer.rs`, `config.rs`, `uri.rs`, `endpoint.rs`, `test_broker.rs`,
`openspec/specs/mqtt/spec.md`, and the rumqttc-v4-next 0.34.0 sources
(registry). Findings:

1. **Native tracked publishes exist.** `AsyncClient::publish_tracked(topic,
   payload, PublishOptions) -> Result<PublishNotice, ClientError>`
   (client.rs:953). The client built by
   `AsyncClient::builder(mqtt_opts).capacity(MAX_INFLIGHT).build()` uses the
   `RequestSender::WithNotice` variant (client.rs:487-502,
   `build_async_client`), so tracking is available with zero
   client-construction changes. `TrackingUnavailable` only applies to
   `from_senders` clients — not ours.
2. **Notice milestones.** `PublishResult::{Qos0Flushed, Qos1(PubAck),
   Qos2Completed(PubComp)}` (notice.rs:52-68). The eventloop state machine
   resolves the notice internally (state.rs:1168-1304): QoS 1 at
   PUBACK; QoS 2 only at PUBCOMP — PUBREC merely transfers the notice to the
   PUBREL stage (`outgoing_rel_notice`). **No `Incoming::PubAck/PubComp`
   observation and no driver/eventloop changes are needed**;
   `publish_tracked().await` awaits channel capacity, the driver's
   `EventLoop::poll` keeps running, the notice resolves via oneshot. No
   `EventLoop::poll` stall path exists.
3. **Admission can block before a post-admission timer would start.**
   `publish_tracked().await` awaits a bounded request-channel send
   (`send_tracked_publish_async`, client.rs:763-781; channel capacity =
   MAX_INFLIGHT). A broker that completes the handshake but never
   acknowledges leaves 16 pkid-allocated requests occupying the channel; a
   17th publish then blocks on admission **before** any per-phase timer
   starts. Therefore the wait must be ONE deadline started before admission
   and covering admission + confirmation (`tokio::time::timeout_at`), not
   separate timeouts.
4. **Failure modes and reconnect semantics differ by session resume.**
   `PublishNoticeError::{Recv, SessionReset, Qos0NotFlushed, SessionPersistence}`
   (notice.rs). On a fresh CONNACK (`session_present=false`) the eventloop
   resets session state and fails ALL pending tracked publishes with
   `SessionReset` (`reconcile_connack_session` →
   `reset_session_state_without_store_invalidation` →
   `drain_pending_as_failed`, eventloop.rs:375-385/682). With the component
   default `cleanSession=true` this happens on every reconnect: a broker drop
   mid-publish surfaces promptly as a `SessionReset` confirmation error —
   the publish does NOT silently replay. Replay-across-reconnect only applies
   when the session resumes (`cleanSession=false` AND broker retains the
   session, `session_present=true`: `clean_with_notices_for_reconnect`,
   eventloop.rs:512). With the broker permanently unreachable the notice
   never resolves — a **bounded deadline is mandatory**.
5. **No deadlock with MAX_INFLIGHT.** Client request channel capacity 16 ==
   semaphore permits 16; a confirmed publish holds its permit across
   admission + confirmation, so at most 16 publishes are queued-but-unacked.
   Burst >16: extra callers block on the semaphore; earlier permits release
   within the shared deadline (success, `SessionReset`, or timeout), so every
   waiter progresses in bounded time. Aborted driver (`DriverHandle::drop`)
   drops the oneshot senders → notices fail with `Recv`. Dropping a publish
   future mid-wait releases its semaphore permit; the queued request, if
   already admitted, is handled by the client state machine (delivery is
   unknown; see the error contract).
6. QoS 0 has no protocol ack; `Qos0Flushed` exists but the mission contract is
   "QoS 0 unchanged, no ack wait".

Confirmation means **broker protocol confirmation** (PUBACK/PUBCOMP from the
broker), not subscriber delivery — subscriber delivery is the consumer's
separate acknowledgment contract in the canon spec.

## Approach

- `MqttEndpointConfig` gains `confirm_publish: bool` (default `false`) and
  `publish_ack_timeout_ms: u64` (default `30_000`). `uri.rs` parses
  `confirmPublish` STRICTLY (`"true"`/`"false"` only; anything else is a
  config error — deliberate deviation from the lenient `retain` pattern) and
  `publishAckTimeoutMs` STRICTLY (must parse as `u64`; parse failure is a
  config error; `validate()` rejects `0`). camelCase matches existing
  params. Strictness rationale: a silently-wrong confirmation timeout is
  dangerous; silence-as-default is reserved for the existing legacy params.
- `producer.rs`: when `config.confirm_publish` and the resolved QoS is 1/2,
  anchor `deadline = Instant::now() + publish_ack_timeout_ms` at
  `Service::call` entry (computed in `call()` before the boxed future, so
  task-scheduling delay cannot extend the bound) and bound THREE phases
  under that one deadline: `timeout_at(deadline, semaphore.acquire())` →
  `timeout_at(deadline, client.publish_tracked(...))` →
  `timeout_at(deadline, notice.wait_async())`. Tokio polls the
  wrapped future BEFORE the timer (time/timeout.rs:210-222), so a phase can
  complete Ok after the deadline has already passed; therefore the
  accept/reject helper checks the deadline FIRST: if `now >= deadline` it
  returns the bounded-wait error whatever the inner result was; only before
  the deadline does it interpret the inner result. Interpretation is
  variant-matched: QoS 1 accepts only `PublishResult::Qos1(_)`, QoS 2 only
  `PublishResult::Qos2Completed(_)`; any other variant (e.g. `Qos1` observed
  for a QoS 2 publish — rumqttc's PUBACK handler matches the outstanding
  pkid without checking QoS, state.rs:1168-1203) is rejected. The helper is
  small and pure so the race is unit-testable deterministically (a ready
  success AND a ready error assessed at or after expiration both yield the
  bounded-wait failure; the same success before expiration is success; the
  same error before expiration is the confirmation-failure error). Covering
  permit acquisition is mandatory: legacy-path QoS 0 callers can hold every
  permit indefinitely while blocked on channel admission when the broker
  never acknowledges (pre-existing fire-and-forget behavior, unchanged);
  without acquire-coverage a confirmed call would hang behind them before
  its timer starts. Error contract:
  - acquire/admission/confirmation deadline exceeded (whatever the inner
    result, including post-expiration success or error) →
    `CamelError::ProcessorError("mqtt producer: publish not confirmed
    within {N}ms: no PUBACK/PUBCOMP from broker (topic '{topic}')")`
  - confirmation result variant does not match the resolved QoS →
    `CamelError::ProcessorError("mqtt producer: publish not confirmed:
    broker returned {got:?} for QoS {n} publish (topic '{topic}')")`
  - `PublishNoticeError` e (incl. `SessionReset` on fresh-session reconnect,
    `Recv` on driver shutdown) → `CamelError::ProcessorError("mqtt producer:
    publish not confirmed: {e}")`
  On failure the exchange fails (standard pipeline error; no route-level
  retry, no connection close). Failure semantics: the error means **no
  broker confirmation within the bound**; delivery after a failure is
  UNKNOWN — a publish that failed during permit acquisition was never sent;
  once channel admission has been attempted the publish may never have been
  delivered, may have been delivered once, or — via client retransmission
  across reconnects — may be delivered more than once (a channel send can
  complete concurrently with the `Elapsed` result and cannot be revoked on
  drop). Default (`confirmPublish=false`) keeps the existing call path
  (permit acquisition → validation → `client.publish`) byte-identical.
- `metadata.rs`: register BOTH new URI params in `MqttMetadataDescriptor`
  (`confirmPublish`, default "false"; `publishAckTimeoutMs`, default
  "30000") and extend the parity test. Mandatory: the R-URI-KNOWN route lint
  (camel-lint `ruriknown.rs`) validates endpoint options against the
  catalog descriptor and reports unregistered options as unknown-option
  ERRORS — routes using an unregistered param would fail lint.
- Semaphore permit is held across the whole deadline-bounded wait (in-flight
  accounting includes unacked publishes; bounds memory and backpressure).
  QoS 0 always uses plain `publish`, even with `confirmPublish=true`.
- rumqttc's protocol in-flight window (default 100) exceeds the client
  request channel capacity (16), so the request channel is the binding
  admission constraint; the 16-permit semaphore mirrors it exactly.
- `test_broker.rs` extension: producer script mode — CONNACK on Connect; on
  Publish respond per-script (PUBACK pkid / PUBREC pkid / nothing); on PubRel
  respond PUBCOMP pkid or withhold; scriptable single-connection variants:
  ack-all, withhold-puback, pubrec-then-withhold-pubcomp, ack-late(count,
  delay-free: released by test via channel), and observed publishes/pkids
  accessors. All writes bounded (reuse `write_bounded`/`INNER_TIMEOUT`);
  tests use bounded `tokio::time::timeout` + short `publishAckTimeoutMs`
  values (no `sleep`-as-sync, `lint-test-sleep`/`lint-unbounded-wait` safe).
- Producer tests (in `producer.rs` `#[cfg(test)]`, reusing the harness —
  it is `#[cfg(test)]`-only, so tests live in-crate):
  - QoS1 acked → ok; QoS1 withheld → timeout error contract; QoS2 completes
    only on PUBCOMP; QoS0/option-off fire-and-forget; URI parse/validation
    cases.
  - **Saturated-offline (two waves, channel admission proven)**: broker
    accepts TCP but withholds CONNACK → wave 1 of 16 confirmed publishes
    fills the request channel (rumqttc's protocol window of 100 exceeds the
    channel capacity of 16, so the channel binds) and times out; wave 2 of
    16 re-acquires the released permits and times out blocked on channel
    admission — both waves return the shared-deadline error in bounded time;
    the broker received no PUBLISH packets.
  - **Permit-exhaustion recovery (SessionReset)**: broker CONNACKs, receives
    the publishes, then drops the connection without acking; 16 concurrent
    confirmed publishes exhaust all permits; the reconnect's fresh CONNACK
    arrives before the deadline → every pending publish fails with the
    SessionReset confirmation error; a 17th publish then completes normally
    only because a permit was released; the broker never re-receives a
    failed publish (no replay after fresh-session failure) and receives the
    publishes in request order (FIFO).
  - **Permit-exhaustion cancellation (progress witness)**: 16 in-flight
    publishes with a withhold-PUBACK broker exhaust all permits; the 16
    holders carry a LONG deadline so none expires during the test; a 17th
    with a UNIQUE topic blocks on permit acquisition; dropping one in-flight
    future releases its permit → the 17th acquires it, the broker observes
    and PUBACKs the unique publish, and the 17th returns SUCCESS before any
    other permit expires (progress proven, not a timeout); producer drops
    cleanly (driver cancelled, no leaked tasks).
  - **QoS-0 saturation regression (staged)**: 16 legacy-path QoS 0
    publishes complete enqueue against a CONNACK-withholding broker
    (filling the request channel and releasing their permits), then 16
    further QoS 0 publishes block on channel admission holding every
    in-flight permit — staged before the confirmed call; the confirmed QoS 1
    call then fails within its deadline while the QoS 0 callers remain
    pending (no hang behind fire-and-forget holders).
  - **Mismatched acknowledgment**: a QoS 2 publish answered with PUBACK
    fails with the mismatch error and is never reported as success
    (harness script mode "PUBACK for a QoS 2 publish").
  - **Deadline-first accept/reject (unit)**: with the pure helper, a ready
    success AND a ready error (e.g. `SessionReset`) assessed at or after
    expiration are both reported as the bounded-wait failure; the same
    success before expiration is success, and the same error before
    expiration is the confirmation-failure error.
  - Burst 20 concurrent confirmed publishes against an acking broker → all
    succeed (semaphore release on success).

## Affected crates

- `camel-component-mqtt`: config fields + URI params + validation, producer
  confirm path, metadata descriptor registration (both new params), test_broker
  producer scripts, tests. No other crates.

## Architecture boundaries

Components-only change; no runtime/DSL/API-layer edits. The producer keeps
its Tower `Service<Exchange>` shape; errors surface as `CamelError` exactly
like the existing publish failure path. Spec delta lands in
`openspec/changes/<name>/specs/mqtt/` (canon `openspec/specs/mqtt/spec.md`
currently covers config suites + consumer manual-ack only) — spec delta, not
`skip_specs`, because this is a new externally observable producer contract.

## Alternatives considered

- Observe `Incoming::PubAck/PubComp` via a side channel from the driver:
  rejected — duplicates state the client already tracks; requires routing
  events out of the eventloop and re-inventing pkid bookkeeping.
- Default-on confirmation: rejected for this slice — silently changes every
  existing MQTT route's latency/failure profile (compat risk); opt-in now,
  default change is a separate decision with its own deprecation cycle.
- Route-level retry of unconfirmed publishes: rejected — rumqttc already
  retransmits pending publishes across reconnects; a second retry layer
  would duplicate delivery and complicate ordering guarantees.

## Phases

Single phase: config/URI + producer path + harness + tests form one coherent
slice (all changes are in one crate, tests exercise the whole contract).
