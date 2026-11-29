# Design: telemetry-docs-guide

## Approach

Write one new page, `docs/src/user-telemetry.md`. The page is a user guide,
not a reference. It answers four questions in the order a user asks them.
Each section states the mechanism, one minimal example, and the boundary the
user must respect.

The page links to the existing reference pages instead of duplicating them:

- `services/tracing.md` for `OtelService`, samplers, and propagation helpers.
- `services/metrics.md` for the `MetricsCollector` trait, the Prometheus
  service, and the full `metric` step reference. The histogram-bucket part of
  that page belongs to mission 651 and is not edited here.

The page is linked from `docs/src/SUMMARY.md` under "Services & observability"
with the label "User telemetry guide".

## Affected crates

- None. This change adds one Markdown page and one `SUMMARY.md` entry.
- Evidence-only references: `camel-core`, `camel-api`, `camel-otel`,
  `camel-prometheus`, `camel-config`, `camel-cli`, `camel-test`.

## Architecture boundaries

The change stays in the documentation layer. It does not touch the runtime,
the DSL, a component, a service, a language, or a function. Examples use the
public surface only: YAML route fields, `Exchange::otel_context`, the
`opentelemetry` global API, and the `metric` step grammar.

## Claim to evidence

Each row is one factual statement planned for the page. `file:line` refers to
the dispatch base, commit `052e0b6f2`.

| # | Claim in the page | Evidence |
|---|---|---|
| 1 | A route invocation opens one root span named exactly the route `id`, kind Internal, attributes `messaging.system=camel`, `route_id`, `correlation_id`. | `crates/camel-core/src/lifecycle/adapters/route_compiler.rs:507-540` |
| 2 | A step span is named `<route id>:<label>` when the step carries a DSL label, else `<route id>:step-<index>`. | `crates/camel-core/src/shared/observability/adapters/tracer.rs:61-64,87`; `route_definition.rs:486-556` |
| 3 | A `to:` step label is `to:<scheme>`, for example `to:direct`, never the full URI. | `crates/camel-core/src/lifecycle/application/route_definition.rs:486-500` |
| 4 | The `metric` step label is `metric`. | `route_definition.rs:555`; `route_definition.rs:2244-2262` |
| 5 | A step span is parented by `exchange.otel_context` and stores its own context back on the exchange. | `tracer.rs:317-350`; `crates/camel-api/src/exchange.rs:171-174` |
| 6 | Span start and end times give each step a duration. Child intervals are contained in the parent interval. | `crates/camel-test/tests/otel_trace_tree_test.rs:134-143` |
| 7 | A `to: direct:x` dispatch makes the target route root a child of the dispatching step span, in one trace. | `crates/camel-test/tests/otel_trace_tree_test.rs:6-20`; `crates/components/camel-direct/src/lib.rs:379-382` |
| 8 | Spans exist only when the pipeline is on. OTel or Prometheus implies the pipeline and spans unless `[observability.tracer] enabled` is explicit. | `crates/camel-config/src/context_ext.rs:1166-1184,1434-1462` |
| 9 | `camel run --otel`, `--otel-endpoint`, and `--service-name` enable OTel. Defaults: `http://localhost:4317`, `rust-camel`. | `crates/camel-cli/src/main.rs:76-94`; `crates/camel-cli/src/commands/run.rs:750-769` |
| 10 | `[observability.otel] enabled = true` is the config equivalent. `enabled` defaults to false. | `crates/camel-config/src/context_ext.rs:563-567,748-795`; `crates/camel-config/src/config.rs:541-590` |
| 11 | OpenTelemetry providers are installed before routes compile: the config path calls `init_tracer_provider()`, and `OtelService::start()` installs the meter provider and any tracer provider still missing. Before that, `global::tracer` and `global::meter` are no-ops. | `crates/camel-config/src/context_ext.rs:785-793`; `crates/services/camel-otel/src/service.rs:411-428,523-561`; `crates/services/camel-otel/CONTEXT.md` invariant "Start before metric use" |
| 12 | A Rust bean reads `exchange.otel_context` as parent and starts a child span with `Tracer::start_with_context`. The bean handler parameter is named `exchange`. | `crates/camel-api/src/exchange.rs:171-174`; `crates/camel-bean-macros/src/handler.rs:109-116` |
| 13 | The Prometheus service reads its own `prometheus` registry. It never reads the OTel meter provider. A bean recording through `global::meter` does not appear at `/metrics`. | `crates/services/camel-prometheus/src/metrics/mod.rs:4,280-330`; `crates/services/camel-otel/src/metrics.rs:167-176` |
| 14 | OTLP metric export runs on a periodic reader. The interval is `metrics_interval_ms`, default 60000. | `crates/camel-config/src/config.rs:2001-2003`; `crates/services/camel-otel/src/service.rs:549-556` |
| 15 | `metric` step grammar: `inc` and/or `record`; counter `by` is a literal and defaults to 1; `record` reads one header, clamps to `[0,max]`, and skips missing, non-numeric, NaN, or infinite values. | `crates/camel-api/src/user_metrics.rs:57-90,319-334,377-409`; `openspec/specs/user-telemetry-metrics/spec.md` |
| 16 | A projected label declares exactly one of `header` or `property` and a non-empty `values` set. A missing key, a non-scalar, or a value outside the set emits `other`. A `simple:` label fails load with `LabelNotClosed`. | `crates/camel-api/src/user_metrics.rs:107-130,268-289,537-550` |
| 17 | Metric names and label keys match `^[a-zA-Z_][a-zA-Z0-9_]*$`; `le`, `quantile`, and `__*` keys are reserved. | `crates/camel-api/src/user_metrics.rs:139-226,465-477` |
| 18 | Prometheus prepends `camel_` to a declared name. OTel maps `_` to `.` and prepends `camel.`. Example: `orders_total` becomes `camel_orders_total` and `camel.orders.total`. | `crates/services/camel-prometheus/src/metrics/mod.rs:13-30`; `crates/services/camel-otel/src/metrics.rs:20-27` |
| 19 | Built-in per-route metric families carry the Prometheus label `route` and the OTel attribute `route.id`. A `metric` step instrument carries only its declared labels. | `crates/services/camel-prometheus/src/metrics/families.rs:105-115`; `crates/services/camel-otel/src/metrics.rs:51-57,184-205`; `crates/camel-api/src/user_metrics.rs:393-405` |
| 20 | OTLP export waits up to 10 s per batch by default. `camel-otel` sets no timeout and disables retries. `OTEL_EXPORTER_OTLP_TIMEOUT` (milliseconds) overrides the default, and the per-signal variables (`OTEL_EXPORTER_OTLP_TRACES_TIMEOUT`, `..._METRICS_TIMEOUT`, `..._LOGS_TIMEOUT`) take precedence over it. | `Cargo.lock:8775-8777`; `crates/services/camel-otel/src/service.rs:200-275`; `opentelemetry-otlp-0.33.1/src/exporter/mod.rs:48-49,430-438`; `opentelemetry-otlp-0.33.1/src/lib.rs:241-264`; bd `rc-uob0o` |
| 21 | Prometheus histogram buckets are fixed at 0.001 to 10. Observations above 10 land in `+Inf`. Per-instrument buckets are out of scope (`rc-rwhld`, mission 651). | `crates/services/camel-prometheus/src/metrics/mod.rs:427-429`; `docs/src/services/metrics.md:161-171`; `crates/services/camel-otel/src/metrics.rs:294-330`; bd `rc-rwhld` |
| 22 | The OTel SDK uses its own default boundaries for histograms that declare none. | `opentelemetry_sdk-0.33.1/src/metrics/pipeline.rs:511-517` |
| 23 | `Exchange::otel_context` is an `opentelemetry` 0.33 `Context`. A bean crate on another release line cannot compile against it, and its `global` calls hit a separate provider copy. `camel_otel::Context` re-exports the type through the facade. | workspace `Cargo.toml:316`; `crates/services/camel-otel/src/lib.rs:14-17`; `crates/camel-api/src/exchange.rs:171-174` |
| 24 | Camel name normalization applies to instruments recorded through `MetricsCollector`. A bean instrument created from its own `global::meter` is exported with the name it declares, with no `camel.` prefix. | `crates/services/camel-otel/src/metrics.rs:20-27,249-283`; `crates/services/camel-prometheus/src/metrics/mod.rs:13-30` |
| 25 | A `metric` step records through the late-bound `MetricsCollector` handle, which composes every registered backend. Both Prometheus and OTel receive the instrument when both services are active. | `crates/camel-api/src/metrics.rs:162-210`; `crates/camel-core/src/context_builder.rs:264-266`; `docs/adr/0066-metrics-collector-binding-and-lifetime.md` Decision 3 |
| 26 | The span contract (root span named `{route_id}`, step spans) is specified in the trace-model spec. | `openspec/specs/trace-model/spec.md:8-21,67-72` |

## Verification plan

- `mdbook build docs` and `mdbook test docs` must exit 0.
- Every fence carries a language tag; Rust blocks are `rust,ignore`.
- Link validation: `docs/book.toml` configures no link checker. The build is
  tested with a broken link to confirm the behaviour, and the result is
  reported in the park. Internal links are checked by hand against the source
  tree.
- Proof run: `cargo test -p camel-test --test otel_trace_tree_test` covers
  claim 1 (root span name only), claim 3, claim 6, claim 7, and the
  `step-<index>` half of claim 2 against the SDK in-memory exporter. Claim 4
  and claim 5 rest on source evidence. The root span kind and attributes of
  claim 1 rest on `route_compiler.rs:507-540`.
- `git diff --stat` must list only `docs/` and `openspec/` paths.

## Alternatives considered

- Extend `services/metrics.md` and `services/tracing.md`. Rejected: mission
  651 edits the same metrics page concurrently, and a single user guide with
  four questions reads better than two reference pages.
- Copy the epic text. Rejected: the epic says 0.69.0. The workspace is
  0.70.0, and the ticket text is not evidence.
- Add a runnable Rust example crate. Rejected: no code change is allowed, and
  an example crate would need a build and a workspace entry.
