# Design: rabbitmq-redelivered-outbound

bd rc-d4nyu · single phase · crates/components/camel-rabbitmq + docs.

## Audit — every producer/consumer of `rabbitmq.redelivered`

Verified in the worktree at main `1ad26153d`:

| # | Site | Role |
|---|------|------|
| A1 | `src/headers.rs:38` | `REDELIVERED_HEADER: &str = "rabbitmq.redelivered"` — the only definition of the name in the workspace |
| A2 | `src/headers.rs:142` (`inbound`) | **Writes** the broker flag (`json!(bool)`) LAST — after the free-form pass (:102-107) and the reserved-property block (:109-140) — so a publisher-set free-form header of the same name cannot spoof it. Called by A3 and A4. |
| A3 | `src/consumer.rs:302` (`inbound_delivery`) | Consumer main path: `inbound` + envelope (exchange/routingKey also written LAST). |
| A4 | `src/reply.rs:404-407` (`headers::inbound`) | Direct reply-to response loop: maps the reply delivery's ACTUAL `delivery.redelivered` flag. |
| A5 | `src/headers.rs:183` (`outbound`) | **Drop list** `DELIVERY_ENVELOPE_HEADERS = [exchange, routingKey]` only; everything else falls to the free-form arm → `rabbitmq.redelivered` serializes as a `LongString` (string `"true"`/`"false"`, not the inbound bool). |
| A6 | `src/producer.rs:58` (`build_properties`) | Every producer publish goes through `outbound` → forwarded exchanges republish the consumed flag. |
| A7 | `src/consumer/reply.rs:164` (`send_reply`) | Reply path: `maybe_reply` copies the route OUT/IN headers (which carry the consumed delivery's flag), then `outbound` → the reply republishes the flag too. |
| A8 | Unit tests `src/headers.rs` | `inbound_maps_redelivered_flag` (:271, inbound bool, both true/false) · `inbound_delivery_maps_exchange_and_routing_key` (:288, envelope keeps flag) · `inbound_delivery_envelope_wins_over_free_form` (:321, spoof guard) · `outbound_drops_delivery_envelope` (:457, drops only exchange/routingKey) · **`delivery_round_trip_keeps_redelivered_unchanged` (:490) — PINS THE OLD FORWARDING BEHAVIOUR: the only OUTBOUND-presence assertion (`forwarded.contains_key(REDELIVERED_HEADER)`, :509, with the "unchanged by this patch" freeze comment from rc-o6hf6) plus broker restamping on the second consume (:517). This test is the one this change rewrites.** |
| A9 | `src/consumer/tests.rs:96-111` (`build_exchange_carries_delivery_envelope`) | Consumer-routed exchange carries `rabbitmq.redelivered` (inbound side only; no outbound assertion). |
| A10 | `docs/src/components/rabbitmq.md` (Headers section) + `crates/components/camel-rabbitmq/README.md` (:180-184, mirrors the guide) | State `rabbitmq.exchange`/`rabbitmq.routingKey` are delivery fields never republished outbound; list `rabbitmq.redelivered` as part of the inbound envelope but do NOT state its outbound disposition. Both need the glossary update. |
| A11 | `tests/publish_roundtrip.rs:202,256` (docker) | INBOUND-only assertions: the consumed exchange carries `rabbitmq.redelivered=false` (broker-provided). No outbound assertion. |
| A12 | `tests/reconnect.rs:324` (docker) | INBOUND-only: a requeued delivery carries `rabbitmq.redelivered=true`. No outbound assertion. |

No other producer or reader of the name exists in the tracked workspace (grep:
`REDELIVERED_HEADER`, `rabbitmq.redelivered`, `redelivered` in
`crates/components/camel-rabbitmq/src/**`, `tests/**`, `docs/**`). Of the existing
assertions, ONLY A8's round-trip test touches the outbound direction (it pins the
old forwarding); A9, A11, A12 and the cited docker requeue checks
(`requeue_opt_in_redelivers`, `stale_tag_after_broker_restart`) inspect inbound
values only.

### Does anything rely on forwarding?

Not in the tracked workspace: no tracked production reader relies on the forwarded
value. Qualification: `outbound` serializes the flag as a free-form `LongString`
(:229-237), so an EXTERNAL AMQP client reading the broker queue could in principle
observe the forwarded string today; this change drops it, which is a visible wire
change for such external observers only. A route reading the Exchange inside the
framework does NOT see that serialization — it sees the camel JSON bool `inbound`
wrote into the Headers map — and the outbound filter does not change that
route-visible view. Inside the framework the name has exactly one semantic producer
(the broker flag at consume time) and no reader: nothing branches on
`rabbitmq.redelivered`; tests only assert presence/value. On any subsequent consume,
`inbound` (:142) overwrites the header from the actual broker flag, so a forwarded
value is never observed internally. Note also: a route-set header under the EXACT
name `rabbitmq.redelivered` is dropped too — `outbound` cannot distinguish it from
the consumer's (same as exchange/routingKey today), and that drop is route-invisible
(the route's own Exchange still carries the value; only the wire publish drops it).
Docker tests that assert the flag (`requeue_opt_in_redelivers`,
`stale_tag_after_broker_restart`, A11/A12) read it on freshly consumed deliveries
(broker-provided), not on republished ones — unaffected.

## Decision (mission preferred default)

**Drop `REDELIVERED_HEADER` outbound.** A producer must not republish a consumed
delivery's redelivery flag; the broker owns the flag per delivery and `inbound`
re-stamps it on every consume. Implementation: add `REDELIVERED_HEADER` to
`DELIVERY_ENVELOPE_HEADERS` (it is a delivery field like exchange/routingKey — not a
basic property, so the `envelope_headers_are_not_reserved` invariant holds) and
update the constant's and `outbound`'s doc comments to name redelivered explicitly.
`build_properties`' rustdoc (producer.rs) also names the exclusion so the producer
glossary is complete: all three delivery fields are excluded from the free-form
rule; producer targeting still comes only from the endpoint URI. The inbound
write-last spoof protection (A2) is untouched. Docs (A10, guide + README) updated to
state the drop. Alternative (document forwarding) rejected: no tracked consumer of a
forwarded value exists (external observers are qualified above) and semantically the
flag belongs to the consumed delivery, not the new one.

No DB/driver/broker probe is required: the change is a pure header-mapping rule,
fully unit-testable (`--lib`); no docker lane.

## Spec disposition

No `openspec/specs/rabbitmq-component/` canon exists (verified: `ls
openspec/specs/` has no rabbitmq entry). Correction per spec-bless round 1: the
archived `2026-10-17-rabbitmq-component` delta does NOT contain an envelope-drop
requirement either — its "Header and property mapping" requirement documents inbound
redelivery mapping and GENERIC free-form forwarding ("free-form headers without a
reserved property meaning SHALL travel as AMQP headers verbatim"), so the
exchange/routingKey drop rule itself was never spec'd anywhere. Per mission order:
`skip_specs: true` in the change `.openspec.yaml` with this reason; full canon sync
(incl. the envelope rule) is bd **rc-gl9dd**, untouched here. `openspec validate
... --json` must pass with skip_specs.

## Test plan (unit, `cargo test -p camel-component-rabbitmq --lib`)

- `outbound_drops_delivery_envelope` — extend: consumed delivery (via
  `inbound_delivery`) redelivered=true → table lacks all three names; route-set
  redelivered name dropped; only `x-custom` survives; nothing leaks into props.
- `delivery_round_trip_keeps_redelivered_unchanged` →
  `delivery_round_trip_rebuilds_redelivered_from_broker`: `forwarded` (outbound of
  the consumed exchange) carries NO envelope names incl. redelivered; second
  `inbound_delivery(&forwarded, …, false, "", "central.q.sosfy")` re-stamps
  `redelivered=false` from the broker flag (new delivery, new flag) and rebuilds the
  envelope from the NEW delivery.
- `inbound_delivery_envelope_wins_over_free_form` — extend: also plant a
  conflicting free-form wire flag `rabbitmq.redelivered` in the `FieldTable` and
  assert the broker boolean (written last) wins — the existing fixture only spoofs
  exchange and routing key.
- `build_properties_drops_redelivered` (`src/producer/tests.rs` or the module's
  existing test home): headers carry `rabbitmq.redelivered=true` (bool) + `x-custom`
  → the properties' attached headers table contains NO `rabbitmq.redelivered` and
  still contains `x-custom` — the actual producer publish entry point, not just the
  mapper.
- `outbound_drops_redelivered_on_reply` (`src/consumer/tests.rs`, existing
  `RecordingReplyPublisher` + `maybe_reply` + `send_reply` seam): the selected route
  message (OUT) carries `rabbitmq.redelivered=true` + a control header `x-route`;
  the ORIGINAL request headers carry `replyTo` + `correlationId` (reply eligibility);
  assert exactly ONE recorded publish whose props' headers table lacks
  `rabbitmq.redelivered` and carries `x-route`.
- Inbound side stays pinned by `inbound_maps_redelivered_flag`,
  `build_exchange_carries_delivery_envelope`, and the extended spoof fixture;
  docker inbound assertions (A11/A12) unchanged and CI-owned.

## Files

- `crates/components/camel-rabbitmq/src/headers.rs` (drop list + doc comments + tests)
- `crates/components/camel-rabbitmq/src/producer.rs` (`build_properties` rustdoc;
  its unit test rides the module's existing test home)
- `crates/components/camel-rabbitmq/src/consumer/tests.rs` (reply-path test)
- `crates/components/camel-rabbitmq/README.md` (Headers section, mirrors the guide)
- `docs/src/components/rabbitmq.md` (Headers section)
