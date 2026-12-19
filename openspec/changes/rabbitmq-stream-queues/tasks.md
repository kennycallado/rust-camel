# Tasks: rabbitmq-stream-queues

Decision (blessed): document stream queues unsupported. Tests 1.1 and 1.3 pin
existing behavior (they pass before and after); Task 1.2 extracts a helper so
the empty consume-arguments contract has a named ratchet point.

## Task 1.1 — Pin fail-closed rejection of stream offset URI options

Files:
- `crates/components/camel-rabbitmq/src/config.rs` (modified — test only, inside the existing `#[cfg(test)] mod tests` at the file end)

Steps:
1. In the `#[cfg(test)] mod tests` module of `crates/components/camel-rabbitmq/src/config.rs`, add test `stream_offset_uri_option_fails_closed` exactly as specified below.
2. No production-code change: `from_uri` already fails closed on unknown parameters (`config.rs:290-296`); this test pins that behavior for stream options.
3. Run the command in Tests; confirm it passes.

Tests:
- name: `stream_offset_uri_option_fails_closed`
- setup: none (pure parse).
- action: call `RabbitEndpointConfig::from_uri("rabbitmq:default?queue=q&x-stream-offset=first")`.
- assert: the result is `Err`; the error message contains both `x-stream-offset` and `unknown query parameter`. Assert via `matches!(err, CamelError::InvalidUri(_))` and a message `contains` check, using `.expect_err("x-stream-offset must fail closed")` for extraction.
- command: `cargo test -p camel-component-rabbitmq --lib stream_offset_uri_option_fails_closed`
- expected: pass before and after this change (behavior-pinning test; no production change in this task).

Acceptance:
- The test above passes.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-rabbitmq --all-targets -- -D warnings` exits 0.

- [x] 1.1

## Task 1.2 — Extract the consume-arguments builder and pin it empty

Files:
- `crates/components/camel-rabbitmq/src/consumer.rs` (modified — helper extraction + two call-site rewires)
- `crates/components/camel-rabbitmq/src/consumer/tests.rs` (modified — test only)

Steps:
1. In `crates/components/camel-rabbitmq/src/consumer/tests.rs`, add test
   `consume_arguments_table_is_empty_by_contract` exactly as specified below
   (visible via the module's existing `use super::*`). Run the command in
   Tests once to confirm the red state: it fails to compile because the
   helper does not exist yet.
2. In `crates/components/camel-rabbitmq/src/consumer.rs`, add a private helper next to `register_consumer`:
   `fn consume_arguments_field_table() -> FieldTable { FieldTable::default() }`
   with a doc comment stating: consume arguments are not supported; the table
   stays empty because `x-stream-offset` and stream group arguments have no
   supported contract (canon requirement "Stream queue consumption is not
   supported"); this function is the single ratchet point both route
   subscription sites consume.
3. Rewire the reopen site in `register_consumer` (`consumer.rs:554`): replace
   `FieldTable::default()` with `consume_arguments_field_table()`.
4. Rewire the initial-start site (`consumer.rs:923`): replace
   `FieldTable::default()` with `consume_arguments_field_table()`. Leave the
   `basic_qos` calls, cleanup, and retry behavior untouched. Do NOT touch
   `reply.rs` (direct reply-to is out of scope).
5. Run the command in Tests; confirm green.

Tests:
- name: `consume_arguments_table_is_empty_by_contract`
- setup: the helper `consume_arguments_field_table` exists in `consumer.rs`.
- action: call `consume_arguments_field_table()`.
- assert: `consume_arguments_field_table().inner().is_empty()` is true; assert with an explicit failure message, e.g. `assert!(consume_arguments_field_table().inner().is_empty(), "consume arguments must stay empty: no stream offset/group contract")`.
- command: `cargo test -p camel-component-rabbitmq --lib consume_arguments_table_is_empty_by_contract`
- expected: fails to compile before the helper exists; passes after.

Acceptance:
- The test above passes; `cargo test -p camel-component-rabbitmq --lib` passes.
- Both route-subscription call sites (`consumer.rs` initial start and `register_consumer`) pass `consume_arguments_field_table()`; grep shows no remaining `FieldTable::default()` in those two calls.
- `reply.rs` is unmodified.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-rabbitmq --all-targets -- -D warnings` exits 0.

- [x] 1.2

## Task 1.3 — Pin x-queue-type declare mapping

Files:
- `crates/components/camel-rabbitmq/src/topology.rs` (modified — test only, inside the existing `#[cfg(test)] mod tests`)

Steps:
1. In the `#[cfg(test)] mod tests` module of `crates/components/camel-rabbitmq/src/topology.rs`, add test `x_queue_type_reaches_queue_declare_mapping` exactly as specified below, following the style of the existing `queue_arguments_map_json_scalars_to_amqp_values` test.
2. No production-code change: `queue_arguments_field_table` (`topology.rs:243`) already maps strings to LongString; this test pins the stream-queue-type pass-through.
3. Run the command in Tests; confirm it passes.

Tests:
- name: `x_queue_type_reaches_queue_declare_mapping`
- setup: none (pure mapping).
- action: parse `RabbitEndpointConfig::from_uri(r#"rabbitmq:default?queue=q&autoDeclare=true&queueArguments={"x-queue-type":"stream"}"#)` and call `queue_arguments_field_table(&config.queue_arguments)`.
- assert: `table.inner().get("x-queue-type")` equals `Some(&AMQPValue::LongString(LongString::from("stream")))`, with an assertion message stating the declare-only pass-through (e.g. `"x-queue-type must map to LongString(\"stream\") for queue_declare"`).
- command: `cargo test -p camel-component-rabbitmq --lib x_queue_type_reaches_queue_declare_mapping`
- expected: pass before and after this change (behavior-pinning test; no production change in this task).

Acceptance:
- The test above passes.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-rabbitmq --all-targets -- -D warnings` exits 0.

- [x] 1.3

## Task 1.4 — Document stream queues unsupported in the component docs

Files:
- `docs/src/components/rabbitmq.md` (modified)

Steps:
1. Add a `## Stream queues` H2 section immediately before `## Limitations`, stating (one idea per sentence, matching the file's existing tone):
   - Stream queues are not supported as a consumer contract.
   - `basic_consume` passes no consume arguments on the initial start and on every reopen, so `x-stream-offset` and stream group arguments cannot be set; the broker's default start position applies if the subscription succeeds.
   - Stream single-active-consumer is unsupported (it requires the native RabbitMQ Stream protocol).
   - The component's local test suite does not validate behavior against a stream queue.
   - A declaration is possible but untested: with `autoDeclare=true`, `queueArguments` can pass `x-queue-type: stream` through to `queue_declare`; durability follows `durableQueue` (default `true`; the parser accepts `false`, but RabbitMQ stream queues must be durable, so the broker would reject that declaration and the route start fails).
   - The non-global `prefetch` (`basic_qos`) is unchanged and broker-supported for stream queues.
   - Unknown stream options fail closed: a URI parameter such as `x-stream-offset` is rejected at parse time.
2. Update the `## Limitations` bullet "Streams, transactions, batching, and a manual ack mode are not supported." to "Streams are not supported as a consumer contract (see [Stream queues](#stream-queues)). Transactions, batching, and a manual ack mode are not supported."
3. Run the command in Tests.

Tests:
- name: `docs stream-queues section renders and existing doctests still pass`
- setup: `docs/src/components/rabbitmq.md` contains the new section.
- action: build and test the book.
- assert: `mdbook test` exits 0; the file contains a `## Stream queues` heading and no "Streams, transactions" bullet anymore.
- command: `nix develop -c bash -c 'cd docs && mdbook test'` (skip wrapping if `$IN_NIX_SHELL` is set)
- expected: pass after the edit; no doctest exists for this page before or after (prose-only change).

Acceptance:
- `mdbook test` exits 0.
- The section contains all seven statements from Steps 1.
- The Limitations bullet no longer lists streams without a pointer to the section.
- `grep -c "x-stream-offset" docs/src/components/rabbitmq.md` >= 1.

- [x] 1.4
