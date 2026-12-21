# Design: cache-eip-scrape-evidence

Evidence-only change: one integration test in
`crates/camel-test/tests/metrics_wiring_test.rs`. This document records the
probe results the implementation builds on (mission 786 order, deliverable 1).

## Probe 1 — the requirement (canon quote)

`openspec/specs/eip-cache/spec.md:844` — "Cache stats observability via OTel
metrics":

> The `CacheSegment` (the compiled form of the `cache` DSL step) SHALL emit
> OpenTelemetry counters `camel.cache.hits` and `camel.cache.misses`
> incremented on every cache-step execution (hit and miss paths respectively)
> via the `RuntimeObservability::metrics()` handle already injected into
> segments ... The counters SHALL be labeled by repository name.

The binding scenario (same requirement, ~:870):

> #### Scenario: cache step hit and miss increment OTel counters
> - **GIVEN** a route with a `cache:` step bound to repository `"memory"`
>   that already holds a fresh entry under key `"k"`, and a test OTel exporter
>   wired
> - **WHEN** the route executes once with key `"k"` (hit), then once with key
>   `"absent"` (miss)
> - **THEN** the test exporter observes one increment of
>   `camel.cache.hits{repository=memory}` and one increment of
>   `camel.cache.misses{repository=memory}`, emitted by the CacheSegment (not
>   by the repository trait method)

The scenario pre-warms the entry; the test reproduces that warm-up by driving
key `k` once first (in a fresh context the repository is empty, so the warm-up
call is itself the first MISS + write-back). Final deterministic counts:
hits >= 1, misses >= 1 (warm-up + absent = 2 misses on the happy path).

## Probe 2 — emission and normalization seams

- Emission sites: `crates/camel-processor/src/cache_eip.rs:323` (HIT) and
  `:340` (MISS) — `self.rt.metrics().record_counter("camel.cache.hits" |
  "camel.cache.misses", 1.0, &[("repository", &self.repository_name)])`,
  synchronous `inc_by` into the collector. The dotted names are the canon's
  (eip-cache spec) instrument names; the exposition names are owned by the
  collector boundary.
- Prometheus normalizer (the boundary that owns the scrape names):
  `camel-prometheus/src/metrics/mod.rs:22-41` `normalize_prom_name` keeps the
  existing `camel.` prefix and sanitizes dots: `camel.cache.hits` →
  `camel_cache_hits` (single prefix; unit coverage at
  `src/metrics/tests.rs:679-684`).
- Rendered family name: dynamic counters are registered as
  `CounterVec::new(Opts::new(&normalized, ...))` (`src/metrics/mod.rs:557`)
  and the prometheus 0.14 text encoder renders the family under the name
  given at registration (no suffix rewriting is recorded in the encoder
  path). The substring-based unit tests do NOT by themselves prove the
  absence of a `_total` suffix (`contains("camel_within_a")` would also match
  `camel_within_a_total`) — the new test's exact line-start sample check IS
  the acceptance evidence for the rendered name
  (`camel_cache_hits{repository="memory"} <value>`).
- `record_counter` increments the registry synchronously before the exchange
  completes, so once the scrape serves the cache-family sample lines, the
  registry already holds the final drive counts (correction for this route:
  the exchange-family sentinel is never rendered — see Probe 3).

## Probe 3 — harness seams (metrics_wiring_test.rs)

Prior-art harness in `crates/camel-test/tests/metrics_wiring_test.rs`:

- `context_from_toml(toml)` (:152) — parses `CamelConfig`, runs
  `configure_context`, registers `DirectComponent`. This is the context seam:
  the prometheus block in TOML wires the real
  `PrometheusMetricsCollector` into the context's runtime observability
  handle.
- `support::stage_prometheus_listener("127.0.0.1")` (`tests/support/mod.rs:56`)
  — binds an ephemeral port and parks the listener in the prometheus
  staged-listener map so `PrometheusService::start` serves that exact socket.
  **The order's `prealloc_port` does not exist in the tree** (grep over
  `crates/camel-test/` returns nothing) — the staged-listener helper IS the
  ephemeral-port seam; recorded here so the plan blesses the real name.
- `poll_metrics_body(port)` (:332) — polls `GET http://127.0.0.1:{port}/metrics`
  until `camel_exchanges_total{` renders, i.e. until at least one exchange
  landed. **Implementation-time correction (worker probe, rc-kah44): that
  sentinel is recorded only by `TracingProcessor`-wrapped `Process` steps
  (`camel-core/src/lifecycle/adapters/route_compiler.rs:231-291` wraps only
  `CompiledStep::Process`); a route whose sole step is a Segment-compiled EIP
  (`cache:` → `CompiledStep::Segment`, core step_compilers :164-218) records
  NO exchange family — the observed scrape of the canon route carries the
  cache families and `camel_route_state` but no `camel_exchanges_total`.**
  So this test does NOT reuse `poll_metrics_body` verbatim: it uses a local
  `poll_cache_scrape_body(port)` variant with the same loop shape (reqwest
  GET, 10s deadline, 100ms poll) that waits for the two cache-family sample
  LINES instead — the families are emitted synchronously inside the pipeline
  before the exchange reply returns, so their appearance is simultaneously
  the route-ran evidence and the assertion target. The shared helper stays
  untouched for the file's other tests.
- Prom TOML block pattern (:359-364):
  `[observability.prometheus] enabled = true, host = "127.0.0.1", port = {port}`.
- Drive idiom: `drive_exchange_to(ctx, endpoint, retry_window)` (:261) —
  fresh direct producer per attempt, `oneshot(InOut)`. **Retry semantics:
  the loop retries on ANY `Err` while inside `retry_window`** (:254-289) —
  the "startup race" framing in the docs is one use, not a restriction of
  what gets retried. For exactly-once counting the harness's established
  idiom is `retry_window = Duration::ZERO` (single-shot, per the
  `drive_exchange_to` doc comment). The new test drives ONE attempt per key
  after `wait_for_started` and asserts every drive returns `Ok`, so cache
  counters cannot double-count by construction. The helper sends a
  body-only message; the cache key is header-driven (`${header.cacheKey}`),
  so the test adds a local `drive_cache_exchange` variant that sets the
  header — same producer/registry idiom, no harness helper modified.
- Startup idiom: `ctx.start()` → `wait_for_started(&ctx, &[route_ids])` →
  drive → scrape → `ctx.stop().await.expect(...)`.
- Absence assertions are an existing idiom in this file and its unit cousins
  (`!body.contains(...)`, e.g. `otel_metrics_omit_step_duration_for_processor_route`),
  so asserting the dotted form is absent mirrors existing strictness.

## Probe 4 — cache route idioms (prior art)

- `cache_eip_smoke.rs` — YAML route `from: direct:start` with a `cache:` step
  keyed by `${header.cacheKey}` and `on_miss: [set_body: "fresh"]`; hits vs
  misses driven by header value: same key twice = hit on the second call;
  absent key = miss. Uses `camel_dsl::parse_yaml` + `add_route`.
- `cache_admin_test.rs` — same YAML idiom, explicit `repository: memory`.
- `cache_resilience.rs` — seeding a fresh context = driving one exchange with
  the key (the write-back performs the seed).
- There is NO `RouteBuilder::cache(...)` builder method — `BuilderStep::Cache`
  is only constructed by the YAML lowering (`camel-builder/src/lib.rs:1630`
  name mapping). So the route MUST come through `camel_dsl::parse_yaml`;
  `camel-dsl` is already a `[dev-dependency]` of camel-test.
- Default repository: `CamelContext` registers
  `MemoryCacheRepository::new("memory", 10_000)` at build time
  (`camel-core/src/context_builder.rs:356`), so a cache step without an
  explicit `repository:` field binds to `memory` — no TOML `cache_repo` block
  needed.

## Probe 5 — test target / feature gate

Command: `cargo test -p camel-test --test metrics_wiring_test`.

Why: the file has no `#![cfg(feature = ...)]` gate (grep `cfg(` returns
nothing) and uses only unconditional dev-deps (`reqwest`, `camel-dsl`,
`camel-prometheus`), so it compiles and runs under default features. The
camel-test lane row (`cargo test -p camel-test --features integration-tests
--no-run`) compiles the whole test surface with the integration feature set —
the new test must also compile there, which the gate table verifies.

## Design decisions

1. **One test, three drives.** Warm-up `k` (miss + write-back), `k` (hit),
   `absent` (miss) — reproduces the canon scenario inside one fresh context.
   Each drive is a SINGLE-SHOT attempt (`retry_window = Duration::ZERO`
   semantics, the harness's exactly-once idiom) after `wait_for_started`,
   wrapped in `tokio::time::timeout(Duration::from_secs(5), …)` (the file's
   established drive idiom), and every drive's result is asserted `Ok` — no
   retry loop, so each counter increments at most once per drive and the
   counts are deterministic by construction. No sleeps.
2. **Assertions (exact sample-line match, not substring):** for each family,
   find the sample LINE that starts with the exact labeled series
   `camel_cache_hits{repository="memory"}` (and the misses counterpart),
   followed by whitespace and a value that parses to the DETERMINISTIC count
   (hits == 1.0, misses == 2.0 on the happy path: warm-up miss + absent-key
   miss). Exact equality excludes the double-emission defect class this
   evidence exists to exclude; a bare
   `contains("camel_cache_hits{...}")` is too weak: it would also match a
   doubled-prefix name like `camel_camel_cache_hits{...}`; line-start
   matching pins the rendered series name exactly. Plus:
   - `!body.contains("camel.cache.")` — the dotted form must not leak into
     the exposition (normalization evidence at the scrape boundary).
3. **No direct `record_counter` / `normalize_prom_name` calls** — the path is
   route run → CacheSegment emission → collector → HTTP scrape, exactly the
   end-to-end shape rc-kah44 asks for. The test doubles as the acceptance
   evidence for the rendered exposition name (no `_total` suffix, single
   `camel_` prefix) at the scrape boundary.
4. **skip_specs: true** — the requirement exists in canon; no delta spec is
   authored (nothing ADDs/AMENDs). Recorded in `.openspec.yaml` with the
   reason; archive must not modify `openspec/specs/`.
5. **Docs**: none — no doc cites the absent scrape test (grep found no
   reference to add). The module doc header of the test file gains one bullet
   describing the new evidence mode, which is part of the test file itself.

## Phases

Single phase: author the test, run it plus the file's existing tests, run the
gate table.
