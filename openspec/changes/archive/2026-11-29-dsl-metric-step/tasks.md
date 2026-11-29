# Tasks: dsl-metric-step

## Reproduction

### Task 0.1: Reproduction probe and e2e test scaffold

**Files:**
- `openspec/changes/dsl-metric-step/probe/REPRO.md` (modified)
- `crates/camel-dsl/tests/metric_step_tests.rs` (new)

**Steps:**
1. Create `crates/camel-dsl/tests/metric_step_tests.rs` containing the `RecordingMetrics` test double, the `run_route` helper, and the counter test body: route `metric: { inc: { name: orders_total, labels: { outcome: success } } }`; send one exchange → exactly one recorded counter `("orders_total", 1.0, [("outcome","success")])`.
2. Run `cargo test -p camel-dsl --test metric_step_tests -- --nocapture`; expect RED: `parse_yaml` fails with `data did not match any variant of untagged enum RouteDslStep`.
3. Append the command and the exact RED output to `probe/REPRO.md` under P1.

**Tests:**
- `metric_step_inc_declares_a_counter`: RED now (unknown step); GREEN after Tasks 1.1, 1.2, 2.1 and 2.2.

**Acceptance:**
- The RED command and output are recorded in `probe/REPRO.md`.
- The test file compiles; the only failure is the expected load rejection.

- [x] 0.1

## camel-api

### Task 1.1: Metric grammar types, load validation, named errors, CamelError variant

**Files:**
- `crates/camel-api/src/user_metrics.rs` (new)
- `crates/camel-api/src/user_metrics_tests.rs` (new)
- `crates/camel-api/src/lib.rs` (modified: `pub mod user_metrics;` + re-exports)
- `crates/camel-api/src/error.rs` (modified: `UserMetric` variant, `Clone` arm, `variant_name` arm, `classify` arm, `variant_name_tests` table row)

**Steps:**
1. Add `pub mod user_metrics;` to `crates/camel-api/src/lib.rs` and re-export `MetricStepSpec`, `CounterSpec`, `HistogramSpec`, `HistogramValueSpec`, `LabelExpr`, `ProjectedLabel`, `OpenLabel`, `MetricInstrument`, `MetricProcessor`, `MetricStepError`.
2. In `crates/camel-api/src/user_metrics.rs`, define the deserializable grammar (`Deserialize`, `Debug`, `Clone`, `PartialEq`, `schemars::JsonSchema`, `ts_rs::TS` on every public type): `MetricStepSpec { inc: Option<CounterSpec>, record: Option<HistogramSpec> }` with `#[serde(deny_unknown_fields)]`; `CounterSpec { name: String, #[serde(default = "default_by")] by: u64, #[serde(default)] labels: BTreeMap<String, LabelExpr> }`; `HistogramSpec { name: String, value: HistogramValueSpec, #[serde(default)] labels: BTreeMap<String, LabelExpr> }`; `HistogramValueSpec { header: String, max: f64 }`; untagged `LabelExpr::{Literal(String), Projected(ProjectedLabel), Open(OpenLabel)}` with `#[serde(untagged)]` (schemars reads the serde attribute; no separate `schemars(untagged)`); `ProjectedLabel { header: Option<String>, property: Option<String>, values: Vec<String> }` and `OpenLabel { simple: String }`, both `deny_unknown_fields`.
3. Define `MetricStepError` (`thiserror::Error`, `#[non_exhaustive]`, `Clone`, `PartialEq`, `Eq`) with the ten design variants: `InstrumentMissing`, `InvalidName { name }`, `InvalidLabelKey { instrument, label }`, `AmbiguousSource { instrument, label }`, `EmptyValueSet { instrument, label }`, `DuplicateValue { instrument, label, value }`, `EmptyValue { instrument, label }`, `LabelNotClosed { instrument, label, expression }`, `InvalidMax { instrument }`, `InvalidValueHeader { instrument }`.
4. Implement `MetricInstrument::from_spec(spec: MetricStepSpec) -> Result<MetricInstrument, MetricStepError>` as the single validating constructor: at least one instrument (`InstrumentMissing`); names match `^[a-zA-Z_][a-zA-Z0-9_]*$` (`InvalidName`); label keys match the same pattern and are not `le`, `quantile`, or `__`-prefixed (`InvalidLabelKey`); a projected label has exactly one of `header`/`property` (`AmbiguousSource`), a non-empty `values` list (`EmptyValueSet`), no empty or duplicate entry, and no explicit `"other"` (`EmptyValue`/`DuplicateValue`); `max` finite and `> 0` (`InvalidMax`); histogram `header` non-blank (`InvalidValueHeader`). The name/key grammar is a hand-written ASCII character check; camel-api has no `regex` dependency.
5. Convert each `LabelExpr` into the private representation now (an enum with a constant arm and a projected arm holding `source` + `Arc<[String]>` declared values); `OpenLabel` returns `LabelNotClosed` with the `simple` text in `expression`. Store the built instruments in private fields on `MetricInstrument` (`#[derive(Debug, Clone)]`).
6. Add `CamelError::UserMetric(#[from] MetricStepError)` in `error.rs`; add its `Clone` arm, `variant_name()` arm (`"UserMetric"`), `classify()` arm (`"config"`), and a row in `variant_name_covers_all_variants`.
7. Wire `#[cfg(test)] #[path = "user_metrics_tests.rs"] mod tests;` at the bottom of `user_metrics.rs` (same pattern as `metrics.rs:477`).
8. Put a doc comment on every new `pub` item, public field and error variant.

**Tests:**
- `grammar_deserializes_counter_and_histogram`: parse `serde_json::json!({"inc":{"name":"a_total","labels":{"outcome":"ok"}},"record":{"name":"b_ms","value":{"header":"h","max":10}}})` into `MetricStepSpec` → both instruments present, `by == 1`, literal label parses; `MetricInstrument::from_spec(spec).is_ok()`.
- `open_label_expression_is_named_load_error`: `MetricInstrument::from_spec` on a spec with `LabelExpr::Open(OpenLabel { simple: "${header.x}".into() })` → `Err(MetricStepError::LabelNotClosed { label, expression, .. })`; message contains the instrument name and label name.
- `empty_step_is_instrument_missing`: `from_spec` with both `None` → `MetricStepError::InstrumentMissing`.
- `invalid_name_and_reserved_label_keys_are_named`: names `"1bad"`, `"has-dash"` → `InvalidName`; label keys `"le"`, `"quantile"`, `"__x"`, `"bad key"` → `InvalidLabelKey`.
- `projection_source_and_values_are_validated`: zero sources and two sources → `AmbiguousSource`; empty values → `EmptyValueSet`; `["a","a"]` and `["a","other"]` → `DuplicateValue`; `[""]` → `EmptyValue`.
- `histogram_bound_is_validated`: `max` of `0.0`, `-1.0`, `f64::INFINITY`, `f64::NAN` → `InvalidMax`; blank header → `InvalidValueHeader`.
- `camel_error_variant_name_and_clone`: `CamelError::UserMetric(MetricStepError::InstrumentMissing).variant_name() == "UserMetric"`; `matches!(e.clone(), CamelError::UserMetric(MetricStepError::InstrumentMissing))`.

**Acceptance:**
- `cargo test -p camel-api --lib` passes.
- `cargo clippy -p camel-api --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-missing-docs-ratchet` exits 0.
- `cargo fmt --check --all` exits 0.
- No public constructor accepts raw label values: `rg 'pub fn [^{]*&\[\(&str, ?&str\)\]' crates/camel-api/src/user_metrics.rs` returns nothing.

- [x] 1.1

### Task 1.2: Total label mapping and the MetricProcessor emission

**Files:**
- `crates/camel-api/src/user_metrics.rs` (modified)
- `crates/camel-api/src/user_metrics_tests.rs` (modified)
- `crates/camel-api/Cargo.toml` (modified: `tracing.workspace = true`)

**Steps:**
1. Add `tracing.workspace = true` to `crates/camel-api/Cargo.toml` (already in the workspace graph; verify with `cargo tree -i tracing -p camel-api`).
2. Add `LabelExpr` resolution: a private `resolve(&Exchange) -> &str` that returns the constant, the matching declared value, or the static `"other"`. Lookup is exact-key: `Message::header` for `header` sources, `Exchange::property` for `property` sources; accept `Value::String`/`Value::Number`/`Value::Bool` as source text, everything else is `"other"`.
3. Add `MetricProcessor` (`#[derive(Clone)]`) holding `Arc<MetricInstrument>` + `Arc<dyn MetricsCollector>`, with `pub fn new(instrument: MetricInstrument, collector: Arc<dyn MetricsCollector>) -> Self`.
4. Implement `tower::Service<Exchange>` for `MetricProcessor` (`Response = Exchange`, `Error = CamelError`, `Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>`): build the label vector only from `resolve`, emit `record_counter(name, by as f64, &labels)` and/or `record_histogram(name, bounded_value, &labels)`, return `Ok(exchange)` unchanged. Emission never fails the route.
5. Histogram value: read the declared header. Accept `Value::Number` (`as_f64`) and `Value::String` parsed with `str::parse::<f64>`; any other value, a missing header, NaN, or infinity is skipped. A skipped observation warns at most once per instrument for its whole life (an `AtomicBool` on the private histogram state); later skips are silent. Fields: instrument name, header key only. Finite values clamp to `[0.0, max]`.
6. Put each `record_counter`/`record_histogram` call behind its own single-line annotation on the physical line immediately before the line where the call expression starts: `// allow-open-label rc-hjw91 (name: operator route config; labels resolved through the instrument's closed set)`. The lint keys off the receiver's start line, so no wrapped comments.
7. Put a doc comment on every new `pub` item and public field.

**Tests:**
- `label_expression_from_a_header_is_mapped_through_the_closed_set`: counter spec with label `{header: "order.channel", values: ["web","mobile"]}`; drive exchanges with header values `web`, `mobile`, `partner`, `""`, and a 10 KB string → recorded label sequence is exactly `["web","mobile","other","other","other"]`.
- `no_code_path_passes_a_raw_string_label`: drive the fixed adversarial corpus `web`, `mobile`, `partner`, `""`, `Web`, `web `, `café`, 10 KB string through the processor, first as header values and then as property values → every recorded label is in `{"web","mobile","other"}`. The absence of a raw-label constructor is enforced by the Task 1.1 `rg` acceptance.
- `histogram_clamps_and_skips`: histogram `{header:"v", max:1000}` with a string header `"2500"` → recorded `1000.0`; a number header `12.5` → `12.5`; `"nope"` and missing header → no record, no panic (two non-numeric exchanges stay silent after the first warning); exchange still returns `Ok`.
- `counter_defaults_to_one_and_never_reads_exchange`: counter without `by` and with a header `big = 999` → recorded value `1.0`.

**Acceptance:**
- `cargo test -p camel-api --lib` passes.
- `cargo clippy -p camel-api --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-missing-docs-ratchet` exits 0.
- `cargo xtask lint-metric-labels` reports no violation in `crates/camel-api/src/user_metrics.rs`.

- [x] 1.2

## Runtime seam

### Task 2.1: BuilderStep lowering seam and exhaustive classification arms

**Files:**
- `crates/camel-core/src/lifecycle/application/route_definition.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/core.rs` (modified)
- `crates/camel-builder/src/lib.rs` (modified)
- `crates/camel-bundles/src/stream_collision.rs` (modified)
- `crates/camel-cli/src/commands/test/beans.rs` (modified)
- `crates/camel-integration-test/src/tier.rs` (modified)
- plus any further exhaustive `BuilderStep` match that `cargo check --workspace` names

**Steps:**
1. `route_definition.rs`: add `Metric { instrument: camel_api::user_metrics::MetricInstrument }` to `BuilderStep`; classify `span_label` → `Some("metric")`, `to_uri_metadata` → `None`, `span_kind_hint` → `SpanKindHint::Internal`.
2. `step_compilers/core.rs`: add the arm
   `BuilderStep::Metric { instrument } => Ok(CompileOutcome::Matched(CompiledStep::Process { processor: camel_api::BoxProcessor::new(camel_api::user_metrics::MetricProcessor::new(instrument, ctx.rt.metrics())), body_contract: None, lifecycle: None, label: None, to_uri: None, kind_hint: camel_api::SpanKindHint::Internal })),`
   (the label/kind/to_uri values are overwritten by the registry, but the fields are required).
3. `camel-builder/src/lib.rs`: `canonical_step_name` arm → `"metric"` (`canonicalize_step` has a wildcard and needs no arm).
4. `camel-bundles/src/stream_collision.rs`, `camel-cli/src/commands/test/beans.rs`, `camel-integration-test/src/tier.rs`: add `BuilderStep::Metric { .. }` to the leaf-variant lists.

**Tests:**
- `builder_step_metric_span_label`: `BuilderStep::Metric { instrument }`.span_label() == `Some("metric")` and `span_kind_hint()` == `Internal` (camel-core unit test).
- The workspace compile is the main assertion: every exhaustive `BuilderStep` match compiles.

**Acceptance:**
- `cargo check --workspace` exits 0.
- `cargo test -p camel-core --lib` passes.
- `cargo clippy --workspace --all-targets -- -D warnings` exits 0 (the four-leg clippy registry is repeated at STAGE 4).

- [x] 2.1

## camel-dsl

### Task 2.2: Metric step AST, declarative lowering, canonical rejection, parity

**Files:**
- `crates/camel-dsl/src/route_ast.rs` (modified)
- `crates/camel-dsl/src/model.rs` (modified)
- `crates/camel-dsl/src/yaml.rs` (modified)
- `crates/camel-dsl/src/compile.rs` (modified)
- `crates/camel-dsl/src/contract.rs` (modified)
- `crates/camel-dsl/src/parity_tests.rs` (modified)
- `crates/camel-api/src/runtime.rs` (modified: canonical excluded-step list)

**Steps:**
1. `route_ast.rs`: add `pub struct MetricStep { pub metric: camel_api::user_metrics::MetricStepSpec }` (schema/TS cfg_attr derives, `deny_unknown_fields`) and `Metric(MetricStep)` to `RouteDslStep`.
2. `model.rs`: add `Metric(camel_api::user_metrics::MetricStepSpec)` to `DeclarativeStep` and map it to a new `DeclarativeStepKind::Metric` in `kind()`.
3. `contract.rs`: add `Metric` to `DeclarativeStepKind` (NOT to `MANDATORY_DECLARATIVE_STEP_KINDS`, so the 42-entry guard is untouched).
4. `yaml.rs`: map `RouteDslStep::Metric(step) => Ok(DeclarativeStep::Metric(step.metric))` in `route_step_to_declarative_step`.
5. `compile.rs`: lower `DeclarativeStep::Metric(spec)` by calling `camel_api::user_metrics::MetricInstrument::from_spec(spec)?` and returning `BuilderStep::Metric { instrument }`. Add the canonical rejection arm (`"canonical v2 does not support step \`metric\`"`), the `declarative_step_name` mapping (`"metric"`), `Metric` to the leaf list in `validate_step` (`compile.rs:2421`), `UserMetric` to `ALL_CAMEL_ERROR_VARIANTS` (30 → 31 in both the `len` and `HashSet` checks of `test_exception_kind_vocabulary_classification_guard`), and `UserMetric` to `STARTUP_UNMATCHABLE_VARIANTS`.
6. `camel-api/src/runtime.rs`: append `"metric"` to `CANONICAL_CONTRACT_EXCLUDED_DECLARATIVE_STEPS`.
7. `parity_tests.rs`: add `RouteDslStep::Metric(_) => ()` to `_assert_all_variants_covered`, a `Metric` parity case (YAML and JSON forms parse to the same `DeclarativeRoute`), and bump `EXPECTED_VARIANTS` from 43 to 44 in `test_variant_count_matches_matrix`.
8. Put a doc comment on every new `pub` item and public field.

**Tests:**
- `test_yaml_json_parity_all_variants` covers the new `Metric` parity case: YAML and JSON parse to equal `DeclarativeRoute`.
- `metric_step_compiles_to_builder_step`: `compile_declarative_step` on a `DeclarativeStep::Metric` with one counter → `Ok(BuilderStep::Metric { .. })`.
- `metric_step_without_instrument_fails_compile`: `DeclarativeStep::Metric(MetricStepSpec { inc: None, record: None })` → `Err(CamelError::UserMetric(MetricStepError::InstrumentMissing))` and the message contains `metric`.
- `canonical_v2_rejects_metric_step`: `compile_declarative_route_to_canonical(route_with_metric, false)` → `Err` whose message contains `metric`.

**Acceptance:**
- `cargo test -p camel-dsl --lib` passes (including the existing exception-kind vocabulary guard with 31 variants).
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-missing-docs-ratchet` exits 0.
- `cargo fmt --check --all` exits 0.

- [x] 2.2

### Task 2.3: End-to-end DSL tests for the three prescribed load/emission cases

**Files:**
- `crates/camel-dsl/tests/metric_step_tests.rs` (modified: extends the Task 0.1 scaffold)

**Steps:**
1. Keep the `RecordingMetrics` test double and `run_route` helper from Task 0.1.
2. Add the histogram and load-error tests with the exact names below.

**Tests:**
- The counter test created in Task 0.1 must now pass (not duplicated here).
- `metric_step_record_declares_a_histogram`: route with `record: { name: order_value_usd, value: { header: order.value, max: 1000 } }` (no labels); exchange header `order.value=12.5` → one recorded histogram `("order_value_usd", 12.5, [])`.
- `label_expression_resolving_to_an_undeclared_value_fails_at_load`: label `{ simple: "${header.channel}" }`; `parse_yaml` → `Err(CamelError::UserMetric(MetricStepError::LabelNotClosed { .. }))` whose message names the instrument and `channel`.

**Acceptance:**
- `cargo test -p camel-dsl --test metric_step_tests` passes.
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0.

- [x] 2.3

## Schema, lint, docs

### Task 3.1: Regenerate the DSL schema and assert the metric step is published

**Files:**
- `schemas/dsl/route-schema.json` (modified, generated)
- `schemas/ts/**` (modified, generated)
- `crates/camel-lint/schema/route-schema.json` (modified, generated)
- `scripts/xtask/src/main.rs` (modified: `export_ts_types` list)
- `crates/camel-dsl/tests/schema_validation.rs` (modified)

**Steps:**
1. Add `ts_export!` calls in `export_ts_types` (`scripts/xtask/src/main.rs:2244`) for `camel_dsl::route_ast::MetricStep` and `camel_api::user_metrics::{MetricStepSpec, CounterSpec, HistogramSpec, HistogramValueSpec, LabelExpr, ProjectedLabel, OpenLabel}`.
2. Run `cargo xtask schema`; confirm it writes `schemas/dsl/route-schema.json`, `schemas/ts/**`, and `crates/camel-lint/schema/route-schema.json`.
3. Add the prescribed test to `schema_validation.rs` using the existing `load_json`/schema helpers.

**Tests:**
- `schema_publishes_the_metric_step`: load `schemas/dsl/route-schema.json`; assert `$defs.MetricStep.properties.metric` exists; assert `$defs.MetricStepSpec.properties.inc` and `.record` are optional instrument properties; assert `$defs.LabelExpr.anyOf` has a string branch, a `ProjectedLabel` branch with `header`/`property`/`values`, and an `OpenLabel` branch with `simple`; assert `$defs.HistogramValueSpec.properties.header` and `.max` exist.

**Acceptance:**
- `cargo xtask schema --check` exits 0.
- `cargo test -p camel-dsl --test schema_validation` passes.

- [x] 3.1

### Task 3.2: Lint test for the annotated emission calls

**Files:**
- `scripts/xtask/src/lint_metric_labels.rs` (modified: tests module only)

**Steps:**
1. Add a test that runs `lint_metric_labels_src(include_str!("../../../crates/camel-api/src/user_metrics.rs"), "crates/camel-api/src/user_metrics.rs")` → zero violations.
2. Build the negative twin by removing every line that contains `allow-open-label` from that same source, then run the lint → at least one violation whose snippet contains `not provably closed`.

**Tests:**
- `lint_metric_labels_accepts_the_declared_names`: real processor source → `Ok(vec![])`; annotation-stripped twin → at least one reported violation.

**Acceptance:**
- `cargo test -p xtask` passes.
- `cargo xtask lint-metric-labels` exits 0.
- No allowlist file added or modified.

- [x] 3.2

### Task 3.3: Metrics documentation section with the cardinality argument

**Files:**
- `docs/src/services/metrics.md` (modified)

**Steps:**
1. Load the `ste-writing` skill (docs/AGENTS.md requires it before editing `.md`).
2. Add one section "User-defined instruments" with the worked YAML example (counter + histogram, literal and projected labels), the resolved-value table (`declared` / `other`), and the ADR-0032 cardinality quote (exchange-derived label values create a new series per value; the closed set prevents it).
3. State the `camel_` name prefix, the fixed histogram buckets (`0.001…10`, values above land in `+Inf`), and the name-reuse drop/tombstone caveat; cite `rc-rwhld` for configurable buckets.
4. Tag every non-Rust fenced block with `yaml` or `text` so `mdbook test` does not compile it as Rust.

**Tests:**
- `mdbook build docs` exercises the page (no executable test; the build and link checks are the acceptance).

**Acceptance:**
- `mdbook build docs` exits 0.
- `mdbook test docs` exits 0.
- The page contains the ADR-0032 quote and the worked example.

- [x] 3.3

## Stage 4 lane note (conductor-owned, not a task)

The touched crates with COMPONENT LANES rows must run their lanes at STAGE 4,
not only `--lib`: camel-api, camel-dsl, camel-core (boundary suite and the
sql deadline-ordering row), camel-builder, camel-bundles (plain and
`--features security`), camel-cli, camel-integration-test and xtask.
