# Proposal: rabbitmq-redelivered-outbound

## Why

bd rc-d4nyu (follow-up from the delivery-envelope patch rc-o6hf6, e_opus review 2026-12-18).
`outbound()` drops only `rabbitmq.exchange` and `rabbitmq.routingKey`
(`DELIVERY_ENVELOPE_HEADERS`), so `rabbitmq.redelivered` — the broker's redelivery
flag written inbound into the camel Headers map — is still serialized outbound as a
free-form AMQP `LongString` header. A consumed exchange forwarded to a producer (or
answered through the direct reply-to path, which also routes through `outbound()`)
republishes the consumed delivery's redelivery flag. A producer must not republish a
consumed delivery's redelivered flag: the new delivery's redelivery state is decided
by the broker at consume time, and the forwarded value is misleading wire noise (it
even changes type: inbound writes a JSON bool, outbound serializes the string
`"true"`/`"false"` as `LongString`).

## What Changes

- Add `REDELIVERED_HEADER` to the outbound drop set (`DELIVERY_ENVELOPE_HEADERS`)
  so no producer/reply publish republishes `rabbitmq.redelivered` (preferred default
  of the mission order; the audit in design.md confirms no tracked production reader
  relies on a forwarded value).
- Update the constant, `outbound()`, and `build_properties()` doc comments; update
  `docs/src/components/rabbitmq.md` and the crate README (Headers sections) to state
  `rabbitmq.redelivered` is also a delivery field not republished outbound.
- Keep the inbound spoof-proof write (LAST, after the free-form pass) unchanged.
- Update the round-trip test that pinned the old behaviour
  (`delivery_round_trip_keeps_redelivered_unchanged`) to the new contract; extend
  `outbound_drops_delivery_envelope` and the inbound spoof fixture (wire flag vs
  broker boolean); add `build_properties` (producer) + reply-path drop tests in the
  crate's unit tests (`cargo test -p camel-component-rabbitmq --lib`).
- Excluded: docker `tests/**` lanes (CI-owned), any canon spec sync (no rabbitmq
  canon spec exists; that is bd rc-gl9dd), inbound mapping behaviour.

## Acceptance criteria

- `inbound` still sets `rabbitmq.redelivered` (bool) on every delivery; the
  write-last spoof protection is intact (wire flag cannot override the broker flag).
- `outbound()` and `build_properties()` drop `rabbitmq.redelivered` (producer path
  and reply path) while a route-set free-form header of another name still travels.
- The old round-trip test is updated to the new contract; envelope/reserved
  behaviour is unchanged.
- Docs (guide + README) state the drop; `cargo test -p camel-component-rabbitmq
  --lib`, clippy `-D warnings`, fmt, and `bash scripts/gates-local.sh` pass.

## Risk budget

Low: one drop-list constant + doc comments (constant, `outbound`, `build_properties`)
+ docs (guide + crate README) + tests. No tracked production reader relies on a
forwarded value (audit in design.md); external AMQP clients observing the legacy
wire `LongString` are the only visible change and are qualified in design.md. A
route reading the Exchange inside the framework does not see the wire serialization,
and the outbound filter does not change that route-visible view. Route-set values
under the exact name `rabbitmq.redelivered` are dropped from the wire publish too
(outbound cannot distinguish them from the consumer's). Out of bounds: reserved
mapping, inbound write order, docker lanes, spec canon.

Affected crates: `camel-component-rabbitmq` (code), `docs` (rabbitmq.md).
Reference: bd rc-d4nyu.
