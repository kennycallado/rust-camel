# Proposal: cache-eip-scrape-evidence

## Why

The `eip-cache` spec requirement "Cache stats observability via OTel metrics"
(`openspec/specs/eip-cache/spec.md` ~:844) promises that the `CacheSegment`
emits the dotted instrument counters `camel.cache.hits` /
`camel.cache.misses` labeled by repository name; the Prometheus collector's
normalizer (`camel-prometheus/src/metrics/mod.rs:22-41`) is the boundary that
owns the exposition names, mapping the dotted built-ins to the single-prefix
families `camel_cache_hits` / `camel_cache_misses`. The
normalize step has unit coverage
(`crates/services/camel-prometheus/src/metrics/tests.rs:679-684`) and the
emission sites are unit-tested, but the owed acceptance evidence — an
end-to-end HTTP scrape of a cache-EIP route asserting both families in one
live `/metrics` body — was never demonstrated (rc-oo2w). bd rc-ubk1v item 1
re-filed this as rc-kah44: `crates/camel-test/tests/metrics_wiring_test.rs`
has zero `cache` matches today.

This change closes the evidence debt with one integration test; it changes no
production behaviour.

## What Changes

- Test-only, one file: `crates/camel-test/tests/metrics_wiring_test.rs` gains
  one `#[tokio::test]` that:
  - builds a context with `[observability.prometheus]` on a staged listener
    port (`support::stage_prometheus_listener`, the harness's ephemeral-port
    seam — the order's `prealloc_port` does not exist in the tree), and a YAML
    route with a `cache:` step on the default `memory` repository (the idiom
    of `cache_eip_smoke.rs`), registered through the harness's
    `context_from_toml`;
  - drives the route three times — warm-up key `k` (MISS + write-back), key
    `k` again (HIT), absent key (MISS) — so both counters increment;
  - scrapes `GET /metrics` via a local cache-family-aware poll (same loop
    shape as the harness's `poll_metrics_body`, which is NOT reusable here:
    a sole-`cache:`-step route is Segment-compiled and renders no
    `camel_exchanges_total`) and asserts,
  for each family, a sample LINE starting with the exact labeled series
  `camel_cache_hits{repository="memory"}` /
  `camel_cache_misses{repository="memory"}` followed by the deterministic
  parsed value (hits == 1.0, misses == 2.0 — line-start match, not a
  substring `contains`, which would also match a doubled-prefix name), and
  that the dotted form `camel.cache.` is absent from the scrape body;
  - never calls `record_counter` or `normalize_prom_name` directly — the
    emission path is the live route + scrape.
- `.openspec.yaml` gains `skip_specs: true`: the requirement already exists in
  canon; no delta spec is authored and archive must not touch
  `openspec/specs/`.

Affected crates: `camel-test` (tests only). No production crate is touched.

Excluded: production code, spec-canon edits, docs/**, new dependencies,
`.opencode/*`, `.github/*`, `flake.nix`, ADRs.

## Acceptance criteria

- The new test (`prometheus_scrape_exposes_cache_eip_hit_miss_families`)
  passes under `cargo test -p camel-test --test metrics_wiring_test` and
  coexists with the existing tests in that binary (no port/state bleed).
- The scrape assertions are end-to-end: route execution → CacheSegment
  emission → PrometheusMetricsCollector registry → HTTP GET body. No direct
  call to `record_counter` or `normalize_prom_name` in the test.
- The labeled families render as exact sample lines with the single `camel_`
  prefix (line-start match; dotted form absent from the scrape body) and
  `repository="memory"` labels, with the deterministic counts (hits 1,
  misses 2) proving exactly-once emission per cache-step execution.
- The target still compiles under the camel-test lane command
  (`cargo test -p camel-test --features integration-tests --no-run`).

## Risk budget

- Acceptable: a new test in an existing integration-test binary using only
  existing harness helpers and dev-dependencies (`camel-dsl`, `reqwest`,
  `camel-prometheus` are already `[dev-dependencies]` of camel-test).
- Determinism: exchanges are driven one SINGLE-SHOT attempt per key
  (`retry_window = Duration::ZERO`, the harness's exactly-once idiom) after
  `wait_for_started`, and each drive's result is asserted `Ok`. Cache
  counters increment synchronously (`inc_by`) inside the pipeline before the
  reply is returned, so by the time `poll_metrics_body` sees
  `camel_exchanges_total{` the cache families are already in the registry.
  No retry loop exists in the test's drive path, so a counter can never be
  incremented twice for one drive. The scrape poll waits for the cache-family
  sample lines themselves (a sole-`cache:`-step route is Segment-compiled and
  renders no `camel_exchanges_total` — verified at implementation), and the
  families are emitted synchronously pre-reply, so the first served scrape
  already holds the final counts.
- Out of bounds: changing `cache_eip.rs` emission, the prometheus collector,
  the normalizer, or any harness helper used by other tests.

Bd: rc-kah44
