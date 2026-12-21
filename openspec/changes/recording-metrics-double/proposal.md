# Proposal: recording-metrics-double

## Why

The inter-phase F4 review of dashboard-observability counted ~10+ private
`impl MetricsCollector for` recording doubles across crates. Repo-wide scan
finds **68 impl sites: 55 recording doubles** (camel-api 6, camel-core 14,
camel-processor 5, camel-cli/config/dsl 4, camel-test 3, camel-component-api
4, components/services 19) plus 13 non-doubles (production/example impls,
non-recording test no-ops, and one raw-string lint fixture). Each recording
copy re-decides storage shape, lock handling, and query helpers, so
assertions drift between suites; the trait grows by one default method per
new signal.

`camel-api` already ships a feature-gated test-support module
(`#[cfg(any(test, feature = "test-support"))] pub mod test_support;` with
`conformance.rs` and `fenced_map.rs`) and every consuming crate
(`camel-processor`, `camel-core`, `camel-test`) already dev-depends on
`camel-api` with `features = ["test-support"]` (ADR-0055 non-cyclic
publish topology). The canonical home costs zero new edges.

## What Changes

- Add ONE canonical recording double,
  `camel_api::test_support::RecordingMetricsCollector` (new
  `test_support/metrics.rs` submodule, re-exported together with
  `MetricEvent` and `CounterRecording = Vec<(String, f64, Vec<(String,
  String)>)>`), recording every one of the trait's **22 methods** (5
  required + 17 default) in call order as `#[non_exhaustive] MetricEvent`s
  with typed fields and a minimal query surface (`events()`, `errors()`,
  `queue_depths()`, `counters() -> CounterRecording`), plus one event-driven
  async helper `wait_for_error(error_type)` backed by `tokio::sync::Notify`,
  `Clone` sharing the log, `Default` + `new()`. `declared_instrument` is
  recorded as a `DeclaredInstrumentQuery { name }` event and returns `None`
  (trait default, no declaration authority). Focused unit tests cover the
  collector itself.
- Migrate ONLY the five camel-processor doubles to it, deleting each local
  double with no forwarding wrapper:
  - `aggregator.rs` `ErrorRecorder` (paused-time wait now calls canonical
    `wait_for_error`)
  - `aggregator.rs` `QueueDepthRecorder`
  - `resequencer/mod.rs` `ErrorRecorder`
  - `idempotent_consumer_tests.rs` `RecordingMetrics`
  - `cache_eip.rs` `RecordingMetricsCollector`
- No production code changes; test-only. Test names and counts stay
  identical; every existing assertion keeps its strength.
- Doubles in other crates are explicitly NOT touched (follow-up list in
  `design.md`).

Affected crates: `camel-api` (test-support helper), `camel-processor`
(migrated doubles). bd: rc-4dvi.

## Acceptance criteria

- `cargo test -p camel-api --features test-support` and
  `cargo test -p camel-api --lib` build and pass with the new collector and
  its unit tests.
- `cargo test -p camel-processor` passes with the five doubles migrated;
  per-suite test counts unchanged (aggregator 64 including argumented
  `#[tokio::test(start_paused = true)]` attributes, resequencer 9,
  idempotent 42, cache_eip 41).
- `cargo test --workspace --lib` passes.
- No assertion weakened: counts, labels, ordering, values, and error
  strings preserved (mapping table in `design.md`), including the
  cache_eip 5 exact-tuple presence checks and 2 name-only absence predicates.
- No `impl MetricsCollector for` double removed outside camel-processor;
  no production behavior change (`cargo build --workspace` clean).
- Gates (all must exit 0):
  - `cargo test -p camel-api --features test-support`
  - `cargo test -p camel-api --lib` (lane row `cargo test -p camel-api`)
  - `cargo test -p camel-processor` (lane row; record before/after counts)
  - `cargo build --workspace`
  - `cargo test --workspace --lib`
  - `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`
  - `cargo clippy -p camel-api -p camel-processor --all-targets -- -D warnings`
  - `cargo fmt --check --all`
  - `bash scripts/gates-local.sh` (transient `systemd-run --user
    --unit=gates-<name> --collect ...` polled in-turn; `nix develop -c bash
    scripts/gates-local.sh` when `$IN_NIX_SHELL` unset; N/A gates enumerated;
    abort/park if `/home/shared` free < 15 G; never detach/no-hang)
  - `openspec validate recording-metrics-double --type change --json`

## Risk budget

Low: the collector is additive feature-gated test-support code; migrations
are cfg(test)-only edits. Two semantic decisions are documented in
`design.md`: `declared_instrument` is recorded as a query event and returns
the default `None` (the canonical collector is never a declaration
authority), and the aggregator paused-time `Notify` wake lives in the
canonical collector's async `wait_for_error` helper, so no local forwarding
wrapper remains. Out of bounds: migrating other crates' doubles, editing
ADR/docs infrastructure, changing the `MetricsCollector` trait, touching
production behavior.
