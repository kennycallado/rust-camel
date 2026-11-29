# Tasks: telemetry-docs-guide

Docs-only change. No source file changes. Every fact below is verified at
commit `052e0b6f2` and is also recorded in `design.md` "Claim to evidence".

## Documentation

### Task 1.1: Author the user telemetry guide page

**Files:**
- `docs/src/user-telemetry.md` (new)
- `docs/src/SUMMARY.md` (modified, one line)

**Steps:**

1. Create `docs/src/user-telemetry.md` with an H1 title
   `# User telemetry guide` and this one-line purpose: this page answers how
   to get spans and metrics from a route or from Rust code, and which limits
   apply today.
2. Add `## I want a span per use case`. State that a `direct:` route is the
   model: the caller keeps a `to: direct:<name>` step and the use case lives
   in its own route. Give a `yaml` block with two routes: `checkout` with
   `from: direct:checkout` and one `to: direct:recalculate` step, and
   `recalculate` with `from: direct:recalculate`, a `log` step, and a
   `metric` step. Add a `text` block with the span tree:
   `checkout`, `checkout:to:direct`, `recalculate`, `recalculate:log`,
   `recalculate:metric`. State that the root span name is exactly the route
   `id` (YAML `id:`, Rust `route_id`), and that a step span is named
   `<route id>:<label>`, for example `to:direct`, or `<route id>:step-<index>`
   when the step has no label. State that a label is the step verb, for
   example `set-header` with a hyphen. State that each span records a start
   and an end time, so each step has a duration with no extra code. State that
   the dispatch nests the target route root under the dispatching step span in
   one trace. Keep three keys apart and name each one: the span attribute
   `route_id`; the built-in Prometheus metric label `route`; the built-in OTel
   metric attribute `route.id`. State that a `metric` step instrument does not
   get a route label unless the author declares one. Cite
   `crates/camel-test/tests/otel_trace_tree_test.rs` as the proof for the
   route root, the `to:direct` name, the nesting, and the interval
   containment, and cite
   `crates/camel-core/src/lifecycle/application/route_definition.rs` for the
   `log` and `metric` labels. State that spans need the OTel service (next
   section) and that `[observability.tracer] enabled = false` turns spans off
   even when OTel is on.
3. Add `## I want metrics from my own code`. Give a `rust,ignore` block with a
   `#[bean_impl]` impl whose method carries `#[handler]` and whose signature
   is
   `pub async fn handle(&self, exchange: &mut Exchange) -> Result<(), CamelError>`
   (the parameter must be named `exchange`). In the handler: clone
   `exchange.otel_context` as the parent; create
   `opentelemetry::global::tracer("order-service")`; start a span named
   `enrich-order` with `.start_with_context(&tracer, &parent)`; derive
   `parent.with_span(span)`; build a counter with
   `opentelemetry::global::meter("order-service").u64_counter("orders_enriched").build()`;
   add one; end the span. State plainly: this works only when the Camel OTel
   service is active. On the CLI that is `camel run --otel`
   (`--otel-endpoint` and `--service-name` imply it); in `Camel.toml` set
   `[observability.otel] enabled = true`; in the Rust API add `OtelService`
   with `with_lifecycle()`. Without it, `global::tracer` and `global::meter`
   return no-op providers and the data is dropped. State plainly: the
   Prometheus endpoint will not see these instruments, because
   `PrometheusService` reads its own `prometheus` registry and never reads the
   OTel meter provider. State that the bean crate must depend on
   `opentelemetry = "0.33"`, the same release line as rust-camel, because
   `exchange.otel_context` is that `Context` type and a second release line
   creates a separate global provider that records nothing. State that a bean
   instrument keeps the name it declares, so `orders_enriched` is exported
   over OTLP as written, with no `camel.` prefix.
4. Add `## I want declarative instruments`. State that the `metric` step
   carries `inc` and/or `record`, at least one. State that the counter `by` is
   a literal (default 1) and that exchange data never raises it. State that
   `record` reads one header under `value: { header, max }`, clamps to
   `[0, max]`, and skips a missing, non-numeric, NaN, or infinite value. State
   that labels are literals or one projection (`header` or `property`, exact
   key) with a non-empty `values` set, that the set must not repeat a value and
   must not list `other`, that a missing key, non-scalar value, or undeclared
   value emits `other`, and that `simple:` fails load with `LabelNotClosed`.
   State the name grammar `^[a-zA-Z_][a-zA-Z0-9_]*$` and the reserved keys
   `le`, `quantile`, `__*`. State that the step records through the
   `MetricsCollector` handle, so every active backend receives it (ADR-0066
   Decision 3). Give one worked `yaml` route with a `set_header` on
   `order.channel`, a `set_header` on `order.latency_seconds`, and a `metric`
   step with `inc` `orders_total` and `record` `order_latency_seconds`
   (`value: { header: order.latency_seconds, max: 5 }`), both using the
   projected `channel` label. State that the instrument carries only its
   declared labels; to split by route, declare a literal label (for example
   `route: checkout`). Give a short `text` block with the name forms for the
   declared `orders_total`: Prometheus `camel_orders_total`, OTel
   `camel.orders.total`. Link to [Metrics](services/metrics.md) for the full
   reference, [ADR-0032](adr/0032-exchange-data-trust-boundary.md) for the
   cardinality rule, and
   [ADR-0066](adr/0066-metrics-collector-binding-and-lifetime.md) for the
   multi-backend fan-out.
5. Add `## Known limits`. One list, each item with a bd id where one exists:
   - OTLP export waits up to 10 s per batch. `camel-otel` sets no timeout and
     disables retries. `OTEL_EXPORTER_OTLP_TIMEOUT` in milliseconds overrides
     the default, and `OTEL_EXPORTER_OTLP_TRACES_TIMEOUT`,
     `OTEL_EXPORTER_OTLP_METRICS_TIMEOUT`, and
     `OTEL_EXPORTER_OTLP_LOGS_TIMEOUT` take precedence over it. Cite
     `rc-uob0o`.
   - OTLP metric export runs on a periodic reader. The default interval is
     60 s (`metrics_interval_ms = 60000`), so a new series can take up to one
     minute to appear. Do not present this as a defect. No bd id.
   - Prometheus histogram buckets are fixed at 0.001 to 10, and an
     observation above 10 lands in `+Inf`. The OTel SDK uses its own default
     boundaries. Per-instrument buckets are tracked in `rc-rwhld` and are out
     of scope for this page. Link to
     [Metrics](services/metrics.md#user-defined-instruments) for the current
     Prometheus caveats.
   - Prometheus and OTel name the same `metric` step instrument differently
     (`orders_total` is `camel_orders_total` in Prometheus and
     `camel.orders.total` in OTLP). A bean instrument keeps its own name.
     Link to [Metrics](services/metrics.md#user-defined-instruments).
6. Add a closing `## References` with links to
   [Metrics](services/metrics.md), [Tracing](services/tracing.md), and
   `crates/services/camel-otel/CONTEXT.md` on GitHub.
7. Every fenced block must carry a language tag: `yaml` for YAML, `text` for
   trees and name tables, `rust,ignore` for Rust. An untagged fence is a test
   failure.
8. Add `  - [User telemetry guide](user-telemetry.md)` to
   `docs/src/SUMMARY.md` under "Services & observability", after the
   `[Tracing](services/tracing.md)` line. Do not edit other SUMMARY lines.
9. Do NOT edit `docs/src/services/metrics.md`. Mission 651 owns its
   histogram-bucket section. Do NOT edit `docs/src/services/tracing.md`.

**Tests:** (executable spec, run from the worktree root)
- `build_page_appears`: setup: page and SUMMARY entry exist. Action:
  `mdbook build docs`. Assert: exit 0 and
  `grep -q 'User telemetry guide' docs/book/user-telemetry.html`.
- `mdbook_test_passes`: setup: page exists. Action: `mdbook test docs`.
  Assert: exit 0.
- `no_untagged_fences`: setup: page exists. Action:
  `awk '/^```/{ if (!open) { if ($0 == "```") { print NR": untagged opener"; bad=1 } open=1 } else { open=0 } } END { exit bad }' docs/src/user-telemetry.md`.
  Assert: exit 0 and no output.
- `required_facts_present`: setup: page exists. Action:
  `grep -q 'step-<index>' docs/src/user-telemetry.md && grep -q -- '--otel' docs/src/user-telemetry.md && grep -q 'route.id' docs/src/user-telemetry.md && grep -q 'rc-uob0o' docs/src/user-telemetry.md && grep -q 'rc-rwhld' docs/src/user-telemetry.md`.
  Assert: exit 0.
- `no_source_or_metrics_page_change`: setup: worktree. Action:
  `git status --porcelain`. Assert: no path under `crates/`; no
  `docs/src/services/metrics.md`.

**Acceptance:**
- `mdbook build docs` exits 0.
- `mdbook test docs` exits 0.
- The built page exists at `docs/book/user-telemetry.html`.
- All five `Tests` checks pass.
- The page states the exact span names, the route label per backend, the
  `--otel` requirement, the Prometheus blind spot, the closed label set with
  `other`, and both bd ids.

- [x] 1.1

### Task 1.2: Verify every claim and run the proof test

**Files:**
- `docs/src/user-telemetry.md` (modified only if a check fails)
- `openspec/changes/telemetry-docs-guide/design.md` (modified only if a
  source line moved)

**Steps:**

1. Run `mdbook build docs` and `mdbook test docs` from the worktree root.
   Record both exit codes.
2. Run the trace-tree proof test with the mission target directory:
   `CARGO_TARGET_DIR=/home/shared/tmp/telemetry-docs-guide/target cargo test -p camel-test --test otel_trace_tree_test`.
   It must pass. It proves claim 1 (root span name only), claim 3, claim 6,
   claim 7, and the `step-<index>` half of claim 2. The root span kind and
   attributes, the `log` and `metric` span names (claim 4), and claim 5 rest
   on source evidence; state that in the park.
3. Check the link behaviour of this book: `docs/book.toml` has no link
   checker. Copy the page to a scratch path under
   `/home/shared/tmp/telemetry-docs-guide/linkcheck/`, add one broken link,
   run `mdbook build docs`, and record whether the build fails. Restore the
   original page. Report the result in the park. Then verify every internal
   link in the page by hand against the file tree.
4. For each row in `design.md` "Claim to evidence", open the cited file and
   confirm the line range still supports the claim. Fix the row if a range
   moved. Do not change a claim to make it pass.
5. Confirm `git -C <worktree> diff --stat` lists only `docs/` and
   `openspec/` paths. Any `crates/**/src/**` path is a hard failure: stop and
   report `blocked: code-change`.
6. Write nothing to `.opencode/`, `opencode.json`, or
   `.opencode/plugins/fleet.js`.

**Tests:**
- `mdbook_build_zero`: `mdbook build docs` exits 0.
- `mdbook_test_zero`: `mdbook test docs` exits 0.
- `trace_tree_proof`: `CARGO_TARGET_DIR=/home/shared/tmp/telemetry-docs-guide/target cargo test -p camel-test --test otel_trace_tree_test` exits 0.
- `docs_only_diff`: `git diff --name-only` matches `^(docs/|openspec/)`.
- `link_behavior_recorded`: the park states whether `mdbook build docs`
  fails on a broken link, with the observed exit code.

**Acceptance:**
- All five checks pass or their observed result is recorded as a documented
  finding (link behaviour is a finding, not a failure).
- The park carries one row per claim: claim, evidence path and line, and the
  command or file that proves it.
- No source path changed.

- [x] 1.2
