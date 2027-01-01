# Proposal: http-consumer-facts-and-tasks

## Why

GitHub AI Scan run 52838952950 reports two defects in the HTTP consumer
(`crates/components/camel-http/src/lib.rs`), both tracked by bd `rc-42wos`:

- **Alert #29:** the consumer sets `CamelHttpMethod`, `CamelHttpPath`,
  `CamelHttpQuery`, and `CamelHttpPath_<param>` before it copies client
  headers into the same case-insensitive header namespace. A client header
  such as `camelhttppath: /evil` deletes the consumer fact and replaces it
  with an attacker-chosen value. A spoofed path can hold `/`, which a
  matched path parameter cannot. ADR-0032 treats exchange data as
  untrusted, so an inbound client header must not overwrite a transport
  fact.
- **Alert #21:** the dispatcher holds the `maxInflightRequests` permit in
  the Axum handler. The 30 s timeout layer releases that permit when it
  drops the handler, but the detached per-request task still owns the
  reply sender, the exchange, and its pending password or pipeline
  admits. A stalled route therefore accumulates tasks past the configured
  bound.

## What Changes

- **Inbound header filter and fact ordering (camel-http):** copy client
  headers first, drop each inbound header whose name starts with `camel`
  case-insensitively, then set the consumer facts last. The consumer facts
  always win. ADR-0057 gains a consumer-request-direction addendum.
- **Permit ownership (camel-http):** `RequestEnvelope` owns the
  `OwnedSemaphorePermit` acquired by the dispatcher. The per-request task
  holds the permit until it ends. The task selects on `reply_tx.closed()`
  before admission (during authentication and channel admission): an
  observable closure wins and no envelope is sent; a successful enqueue
  is admitted and not revoked.
- **Spec deltas:** `http-emission-correctness` owns the inbound
  header-ingestion rule (ADR-0057 direction). `camel-http` owns the
  permit lifetime and 503 bound rule.
- **Tests:** red-first unit tests on the header-building helper, the
  filter predicate, and the extracted per-request task. No sleeps and no
  free ports.

Explicitly excluded: no change to the producer outbound policy, the
consumer response filter, the timeout value, or other crates.

## Acceptance criteria

- A client `camelhttppath: /evil` leaves `header("CamelHttpPath")` equal
  to the real path.
- A client `camelhttppath_id: ../x` does not override the matched
  `CamelHttpPath_id` value.
- A normal `X-Foo` request header still arrives.
- The inbound filter drops names starting with `camel` in any letter case.
- With `maxInflightRequests=1` and a stalled pipeline, dropping the
  dispatch handler keeps the permit held until the task ends, and a
  second matched request gets 503.
- An observable reply closure before admission wins the select and sends
  no envelope; a successful enqueue is not revoked.
- ADR-0057 documents the consumer request direction.
- `openspec validate http-consumer-facts-and-tasks --type change --strict
  --json` exits 0.

## Risk budget

Acceptable: internal signature changes to `RequestEnvelope` and an
extracted per-request helper inside camel-http. Out of bounds: changing
the producer header policy, changing the response filter, raising the
timeout, or touching crates outside camel-http.
