# Tasks: rabbitmq-redelivered-outbound

Single phase. Spec bless: `sha256:5b6b43bfcd689fd6defeaad472449d1c08ee5b4018d164e7086ab288f1b5624e` (e_gpt, 2026-12-19, 2 rounds). No NEW symbols are introduced by this change: the only code change is membership of the existing `REDELIVERED_HEADER` constant in the existing `DELIVERY_ENVELOPE_HEADERS` slice plus doc comments and tests.

## camel-component-rabbitmq

### Task 1.1: Drop `rabbitmq.redelivered` outbound + mapper unit tests

**Files:**
- `crates/components/camel-rabbitmq/src/headers.rs` (modified)

**Steps:**
1. FIRST, rewrite `delivery_round_trip_keeps_redelivered_unchanged` (line 490) into `delivery_round_trip_rebuilds_redelivered_from_broker` — BEFORE touching the drop list: same first delivery (`inbound_delivery` with `x-custom`, flag `true`, `"amq.topic"`, `"dev.t-01.evento"`); DELETE the stale forwarding assertion `forwarded.contains_key(REDELIVERED_HEADER)` and its "rabbitmq.redelivered handling is unchanged by this patch" comment (the old pin, :508-511); assert instead that the outbound table contains NONE of the three envelope names; second delivery `inbound_delivery(&forwarded, &props, false, "", "central.q.sosfy")` re-stamps `rabbitmq.redelivered == json!(false)` from the broker flag and rebuilds exchange `""` / routing key `"central.q.sosfy"`; `x-custom` survives.
2. Run `cargo test -p camel-component-rabbitmq --lib delivery_round_trip_rebuilds_redelivered_from_broker` and REQUIRE the red: it must fail at the new absence assertion (current code forwards the flag). Record the failure output in the task report. If it does not fail, STOP and report `test-design-gap: red state not achieved`.
3. NOW add `REDELIVERED_HEADER` to `DELIVERY_ENVELOPE_HEADERS` (`src/headers.rs:56`), so the slice is `&[EXCHANGE_HEADER, ROUTING_KEY_HEADER, REDELIVERED_HEADER]`.
4. Update the `DELIVERY_ENVELOPE_HEADERS` doc comment (lines 50-55) to name all three fields explicitly: exchange, routing key, and the broker redelivery flag are delivery fields describing the consumed delivery only; [`outbound`] drops them so no publish republishes them; the producer target still comes only from the endpoint URI.
5. Update the `outbound` doc comment (lines 168-177) with the correct attribution: `inbound` stamps `rabbitmq.redelivered` from the broker flag (write-last, :142); `inbound_delivery` adds `rabbitmq.exchange` and `rabbitmq.routingKey` (write-last, :162-164) — all three describe the inbound delivery and [`outbound`] drops them so no publish republishes them. Do NOT attribute exchange/routing-key stamping to `inbound`.
6. Re-run the rewritten test — it must now pass — and extend `inbound_delivery_envelope_wins_over_free_form` (line 321): insert `ShortString::from(REDELIVERED_HEADER)` → `AMQPValue::LongString(LongString::from("true"))` into the spoofing `FieldTable` while passing broker flag `false`; assert `headers.get(REDELIVERED_HEADER) == Some(&json!(false))` — the broker boolean written last wins over the wire flag.
7. Extend `outbound_drops_delivery_envelope` (line 457): the consumed delivery already carries the flag via `inbound_delivery(&FieldTable::default(), &BasicProperties::default(), true, "amq.topic", "dev.t-01.evento")` — assert `!table.contains_key(REDELIVERED_HEADER)` next to the existing exchange/routing-key assertions; in the route-set block add `headers.insert(REDELIVERED_HEADER.to_string(), json!(true))` and keep the assertion `table.inner().len() == 1` (only `x-custom` survives) with `props == BasicProperties::default()`.
8. Do NOT touch `inbound` (:99-144): the write-last order (:142) and its bool serialization are the spoof protection under test and stay byte-identical.

**Tests:**
- `inbound_delivery_envelope_wins_over_free_form` (extend): setup = spoofing table with exchange/routingKey LongStrings plus a conflicting `rabbitmq.redelivered` LongString `"true"`; action = `inbound_delivery(&table, &props, false, "amq.topic", "dev.t-02.evento")`; assert = `headers.get(REDELIVERED_HEADER) == Some(&json!(false))` (broker flag wins), exchange/routing-key assertions unchanged.
- `delivery_round_trip_rebuilds_redelivered_from_broker` (rewrite): setup = table with `x-custom`; action = `inbound_delivery(&table, &BasicProperties::default(), true, "amq.topic", "dev.t-01.evento")` → `outbound` → `inbound_delivery(&forwarded, &props, false, "", "central.q.sosfy")`; assert = forwarded table lacks all three envelope names; second headers: `x-custom == json!("abc")`, `REDELIVERED_HEADER == json!(false)`, `EXCHANGE_HEADER == json!("")`, `ROUTING_KEY_HEADER == json!("central.q.sosfy")`.
- `outbound_drops_delivery_envelope` (extend): setup = the consumed delivery above and a route-set Headers map with all three names + `x-custom`; action = `outbound`; assert = table lacks `REDELIVERED_HEADER`/`EXCHANGE_HEADER`/`ROUTING_KEY_HEADER`, `table.inner().len() == 1`, `props` default.
- Existing `inbound_maps_redelivered_flag` (:271) must keep passing unchanged (inbound contract pinned).

**Acceptance:**
- `cargo test -p camel-component-rabbitmq --lib` exits 0 with the four tests above green.
- Red-first proof (step 2): the rewritten round-trip test FAILED at the absence assertion against the pre-change drop list — the failing test output is quoted in the task report (no stash needed; the red run itself is the proof).
- `cargo fmt --check --all` and `cargo clippy -p camel-component-rabbitmq --all-targets -- -D warnings` exit 0.
- `cargo xtask lint-unwrap` exits 0 (no new unwraps; tests use `unwrap_or_else(std::sync::PoisonError::into_inner)` style only where already present).

- [x] 1.1

### Task 1.2: Pin the producer publish path (`build_properties`)

**Files:**
- `crates/components/camel-rabbitmq/src/producer.rs` (modified — doc comment only)
- `crates/components/camel-rabbitmq/src/producer/tests.rs` (modified)

**Steps:**
1. Update the `build_properties` doc comment (`src/producer.rs:45-56`) to name the exclusion: the delivery fields `rabbitmq.exchange`, `rabbitmq.routingKey`, and `rabbitmq.redelivered` are dropped by [`crate::headers::outbound`] and never ride a publish; the publish target still comes only from the endpoint URI.
2. In `src/producer/tests.rs`, add `build_properties_drops_redelivered` next to the existing `build_properties` tests: build `camel_api::Headers` with `REDELIVERED_HEADER` → `json!(true)` and `x-custom` → `json!("abc")`; call `build_properties(true, None, &headers)`; assert the returned properties' headers table (`props.headers().as_ref().expect("table attached")`) does NOT contain the key `REDELIVERED_HEADER`, DOES contain `x-custom` mapped as `AMQPValue::LongString` with bytes `b"abc"`, and `delivery_mode() == &Some(2)` (persistent unchanged).

**Tests:**
- `build_properties_drops_redelivered`: setup = Headers with `rabbitmq.redelivered=true` + `x-custom=abc`; action = `build_properties(true, None, &headers)`; assert = attached table has no `rabbitmq.redelivered`, has `x-custom` as `LongString(b"abc")`, `delivery_mode()==Some(2)`. Command: `cargo test -p camel-component-rabbitmq --lib build_properties_drops_redelivered`. Expected: green after Task 1.1 (the drop is the mapper's), and the test would fail against main's code (flag forwarded) — state that dependency in the task report.

**Acceptance:**
- `cargo test -p camel-component-rabbitmq --lib` exits 0.
- `cargo clippy -p camel-component-rabbitmq --all-targets -- -D warnings` and `cargo fmt --check --all` exit 0.
- `grep -c "redelivered" crates/components/camel-rabbitmq/src/producer.rs` ≥ 1 (rustdoc names the field).

- [x] 1.2

### Task 1.3: Pin the reply path (`send_reply`)

**Files:**
- `crates/components/camel-rabbitmq/src/consumer/tests.rs` (modified)

**Steps:**
1. Add `outbound_drops_redelivered_on_reply` next to the existing `reply_sent_after_route_success` test, reusing `RecordingReplyPublisher` and `request_reply_headers()`: the ORIGINAL request headers are `request_reply_headers()` (replyTo `amq.rabbitmq.reply-to.g1`, correlationId `c1` — the eligibility snapshot); the route OUT message has a materializable body (`Message::new(Body::Bytes(Bytes::from_static(b"out")))`, mirroring the neighboring test's OUT construction) and carries headers `REDELIVERED_HEADER` → `json!(true)` (the consumed delivery's flag riding the selected message) and `x-route` → `json!("keep")` (control header proving non-envelope headers still travel).
2. Act: `maybe_reply(&Ok(exchange), &original)` → expect an intent; `send_reply(&intent, &publisher).await` → expect `Ok`.
3. Assert: `publisher.recorded()` has exactly one call; the recorded `props.headers()` table does NOT contain `REDELIVERED_HEADER` and DOES contain `x-route` as a `LongString`; `delivery_mode() == &Some(1)` (transient unchanged); `correlation_id == "c1"` (existing enforcement untouched).

**Tests:**
- `outbound_drops_redelivered_on_reply`: setup = Ok route with OUT message carrying `rabbitmq.redelivered=true` + `x-route`, original headers with replyTo+correlationId, `RecordingReplyPublisher::default()`; action = `maybe_reply` + `send_reply`; assert = exactly one recorded publish whose table lacks `rabbitmq.redelivered`, carries `x-route`, `delivery_mode()==Some(1)`, correlation `c1`. Command: `cargo test -p camel-component-rabbitmq --lib outbound_drops_redelivered_on_reply`. Expected: green after Task 1.1; would fail against main's code.

**Acceptance:**
- `cargo test -p camel-component-rabbitmq --lib` exits 0 (all reply tests, including the pre-existing ones, stay green).
- `cargo clippy -p camel-component-rabbitmq --all-targets -- -D warnings` and `cargo fmt --check --all` exit 0.

- [x] 1.3

## docs

### Task 2.1: State the drop in the guide and the crate README

**Files:**
- `docs/src/components/rabbitmq.md` (modified — Headers and properties section only)
- `crates/components/camel-rabbitmq/README.md` (modified — same section, mirrors the guide)

**Steps:**
1. In `docs/src/components/rabbitmq.md` (Headers and properties section), REPLACE the existing delivery-fields sentence (the one beginning "`rabbitmq.exchange` and `rabbitmq.routingKey` are delivery fields, not basic properties:") with: "`rabbitmq.redelivered`, `rabbitmq.exchange` and `rabbitmq.routingKey` are delivery fields, not basic properties: a producer never republishes them (they are dropped when headers are serialized outbound) and takes its target from the URI." Do NOT repeat the `(empty for the default exchange)` / `(the publish routing key, not the binding pattern)` parentheticals — the preceding envelope sentence (kept untouched) already carries them. Keep the rest of the paragraph (envelope written after free-form headers; spoof guard; timestamp sentence) untouched.
2. Apply the SAME edit to `crates/components/camel-rabbitmq/README.md`'s mirrored delivery-fields sentence (around lines 184-185), keeping the README's own envelope sentence wording (it differs slightly from the guide's; leave it as-is).
3. Run `rg -n "delivery fields" docs/src/components/rabbitmq.md crates/components/camel-rabbitmq/README.md` and confirm both files now state that `rabbitmq.redelivered` is a delivery field dropped outbound.

**Tests:**
- No Rust test; verification is the grep above plus the gate sweep's doc gates (`lint-doc-links` runs in `scripts/gates-local.sh`; `doc-guide-test` is CI-owned and skipped locally).

**Acceptance:**
- Both files state the three-field drop; no other paragraph in either file is modified (`git diff --stat` shows the two files with small line deltas only).
- `bash scripts/gates-local.sh` (STAGE 4 sweep) exits 0, covering `lint-doc-links` and `lint-context-citations` on the touched docs.

- [x] 2.1
