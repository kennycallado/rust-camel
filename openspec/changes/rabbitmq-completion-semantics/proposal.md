# Proposal: rabbitmq-completion-semantics

## Why

`rc-dqply` is the RabbitMQ implementation slice of the canonical
delivery-completion semantics contract
(`openspec/specs/delivery-completion-semantics/spec.md`) and the archived
`delivery-completion-contract` design. The RabbitMQ producer always enables
publisher confirms and bounds the wait with `confirmTimeout` (default 5000 ms),
but the contract's uncertainty rule is not proven by acceptance tests and not
stated plainly in the component docs: a confirm timeout after `basic_publish`
does not prove nondelivery. The same holds for the consumer stale-tag rule: a
route that completes after the connection generation changed must not ack or
nack and must record no consume outcome.

## What Changes

Affected crate: `camel-component-rabbitmq` only, plus this change directory.

- **Producer acceptance test** (`tests/publisher_confirms.rs`, docker-gated
  reusing the existing fixture and `pause`/`unpause` harness):
  - extend `confirm_timeout_fails_exchange`: a publish whose confirm times out
    while the broker is paused still lands on the queue after unpause, so
    expiry does not prove nondelivery; the error is the `ProcessorError`
    confirm-timeout text rendering the default exchange and routing key; the
    recording observer shows the warmup success then one recorded publish
    failure; the bounded queue read observes the stalled payload. No-retry stays
    a source-inspected contract, not an inference from this test.
- **Producer cache-invalidation regression** (`src/producer/tests.rs`,
  docker-gated via `docker_fixture`, in-crate so it can read the private
  cache): `confirm_timeout_invalidates_cache_before_unpause_and_next_publish_uses_same_connection`
  warms the cached confirm channel, times out with the broker paused, asserts
  the cache entry is empty and the original channel is closing BEFORE unpause,
  then asserts the next confirmed publish succeeds on a fresh channel id with
  the same connection generation (cache repopulated, connection not reset).
- **Consumer acceptance test** (`tests/reconnect.rs`, docker-gated): extend the
  existing `stale_tag_after_broker_restart` test (no duplicated restart
  sequence) with `RecordingRuntimeObservability::new(true)` and asserted reply
  submissions, observes one consume outcome at a time (the stale tag records
  none; the redelivery and a fresh marker each record one), the broker
  redelivers with `rabbitmq.redelivered=true`, the fresh redelivery and the
  subsequent fresh message ride the same reconnected connection/generation
  (identity and generation checks), and the final exact metrics after stop are
  two consume successes with no errors. Zero ack/nack calls are NOT inferred
  from this restart test — redelivery, logs, and metrics do not prove them —
  and are attributed to the broker-free `RecordingAcker` coverage instead.
- **Local unit coverage** (`src/producer/tests.rs`,
  `src/consumer/tests.rs`): completion-contract defaults unchanged;
  `ConfirmTimeout` error shape names the target; extend the existing
  `consume_outcome_tracks_applied_dispositions_only` with a stale-failure run
  so the broker-free `RecordingAcker` proves a stale success and a stale
  failure both issue zero ack/nack calls and record no consume outcome.
- **Documentation** (`crates/components/camel-rabbitmq/CONTEXT.md`,
  `README.md`): state the confirm-timeout uncertainty rule per lane (cached
  InOnly invalidation + best-effort 1 s close, dedicated mandatory channel
  close, InOut lane retirement without explicit close; lane-admission timeout
  is not sent while post-publish timeout is unknown; delivery unknown after
  `basic_publish`; no component retry; fresh channel next) and that a dropped
  stale tag records no consume outcome.
- **Spec delta:** `rabbitmq-component` confirm-timeout scenario clarified to
  confirmTimeout + separate 1 s best-effort close bound (wording only; e_opus
  ruling 2026-12-27).

Explicitly excluded: production semantics or default changes (confirms always
on, `confirmTimeout=5000`, `mandatory=false`, `requeueOnFailure=false`,
`autoDeclare=false` remain); other crates; canonical spec edits; docs/**
(existing crate docs only); ADRs; CI workflows.

## Acceptance criteria

- New acceptance tests compile with
  `cargo test -p camel-component-rabbitmq --no-run`; compilation is not runtime
  evidence. Runtime acceptance requires a Docker-capable runner with
  `RABBITMQ_ITEST=1` running the declared `AGENTS.md` `## COMPONENT LANES`
  docker command (`cargo test -p camel-component-rabbitmq`); the repository has
  no dedicated CI workflow today, this slice adds none, and the park reports
  `integration-verification-deferred-to-CI` (mission order).
- `cargo test -p camel-component-rabbitmq --lib`,
  `cargo clippy -p camel-component-rabbitmq --all-targets -- -D warnings`,
  `cargo fmt --check --all`, `cargo build --workspace`,
  `cargo test --workspace --lib`,
  `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`,
  `openspec validate rabbitmq-completion-semantics --type change --json`, and
  `bash scripts/gates-local.sh` exit 0 (N/A/docker-deferred enumerated).
- The change implements already-canonical requirements and changes no normative
  behavior; the single spec delta only clarifies the stale confirm-timeout bound
  wording to match the delivery-completion semantics contract (e_opus ruling
  2026-12-27).

## Risk budget

- Acceptable: new docker-gated tests fail visibly on a Docker-capable run if a
  future change breaks the uncertainty or stale-tag rule; docs wording is
  component-local.
- Out of bounds: changing defaults, production code paths, public API, other
  crates, canonical specs, CI files, or tests that require a hidden broker
  hook.
