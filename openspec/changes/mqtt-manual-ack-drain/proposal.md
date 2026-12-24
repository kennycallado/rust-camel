# Proposal: mqtt-manual-ack-drain

## Why

`camel-mqtt` with `ackMode=manual` deadlocks when more than 10 messages are in
flight (user report on v0.74.0, bd rc-fas4x). With a broker inflight window of
20, only 11/100 messages are processed; with a window of 10, 100/100 complete.
The consumer builds the `AsyncClient` with `.capacity(10)` (bounded request
channel) and awaits `client.ack(&publish).await` inline inside the
`EventLoop::poll()` loop. When the channel is full, the 11th ack blocks the
only task that could call `poll()`, so the channel never drains: classic
self-deadlock. Manual-ack mode is unusable above the channel capacity, which
breaks at-least-once processing for real broker workloads.

## What Changes

- Affected crate: `crates/components/camel-mqtt` (package
  `camel-component-mqtt`) only. bd: rc-fas4x.
- Consumer client construction switches the request channel from
  `.capacity(10)` to `.unbounded()`, removing the poll-loop starvation while
  keeping the single-task loop, reconnect handling, metrics, and shutdown
  behavior intact.
- A regression suite drives the real `run_consumer_loop` (real
  `AsyncClient` + `EventLoop`) against an in-test fake MQTT 3.1.1 broker over
  TCP, proving manual-ack processing completes for >10 inflight messages and
  pinning ack-after-success, failure (no-ack + connection close), and
  auto-mode behavior.
- Delta spec added to `openspec/specs/mqtt/` canon (manual-ack drain
  progress). No `docs/**` edits; mirror items recorded in design.md.

Excluded: producer-side changes, reconnect-policy changes, workspace/seam
changes, live-broker integration lanes (CI territory).

## Acceptance criteria

- Manual-ack mode with >10 inflight QoS1 messages processes and acks all
  messages without stalling (regression test green; times out pre-fix).
- Ack-after-success is a structural property of the unchanged code path
  (`consumer.rs:281-283`: `send_and_wait` then `client.ack().await` in the
  same poll arm), verified by code review; the failure fixture proves: the
  injected `Err` is returned, no wire PUBACK for the failed message, and
  the connection closed (at-least-once preserved).
- Auto ack mode behavior unchanged (delivery completes; the state machine
  emits exactly one PUBACK per fixture packet id 1..25, without consumer
  involvement).
- `cargo test -p camel-component-mqtt`, workspace build, workspace `--lib`
  tests, hexagonal boundary test, clippy `-D warnings`, fmt, and
  `scripts/gates-local.sh` pass; `openspec validate` passes.

## Risk budget

- Acceptable: both client request queues (`requests` and `control_requests`)
  become unbounded. Buildup is driven by the network read-batch size, the
  control-drain cadence, and the configured subscription count (subscribe
  requests accrue inline, one per filter); each entry is a small enum value.
- Out of bounds: changing ack ordering, at-least-once semantics, auto mode,
  or the reconnect state machine; touching crates other than
  `camel-component-mqtt`; live-broker test dependencies. Pipeline failure
  closes the connection; the broker redelivers only if the session is
  retained (this fixture does not prove redelivery).
