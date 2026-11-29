# Tasks: config-metrics-instruments

## camel-api

### Task 1.1: Context declaration grammar, resolved model, and named validation

**Files:**
- `crates/camel-api/src/config_instruments.rs` (new)
- `crates/camel-api/src/user_metrics.rs` (modified)
- `crates/camel-api/src/user_metrics_tests.rs` (modified)
- `crates/camel-api/src/lib.rs` (modified)

**Steps:**
1. In `user_metrics.rs`, extract three crate-private neutral validators and make the existing step builders map their defects to the existing `MetricStepError` variants without changing validation order:
   - `pub(crate) enum BucketDefect { Empty, TooMany { count }, Invalid { index, value: String }, NotIncreasing { index } }` and `pub(crate) fn validate_bucket_list(list: &[f64]) -> Result<(), BucketDefect>`; `build_buckets` calls it and maps to `EmptyBucketList`, `TooManyBuckets`, `InvalidBucket`, `BucketsNotIncreasing`.
   - `pub(crate) enum LabelKeyDefect { Invalid, Reserved }` and `pub(crate) fn validate_label_key(key: &str) -> Result<(), LabelKeyDefect>`; it reserves only `le`, `quantile`, and `__*` (never `route`, which inline steps may declare), and `build_labels` maps the defect to `InvalidLabelKey`. `from_specs` checks `route` itself as `ReservedLabelName`.
   - `pub(crate) enum ValueSetDefect { EmptySet, EmptyValue, DuplicateValue(String) }` and `pub(crate) fn validate_value_set(values: &[String]) -> Result<(), ValueSetDefect>`; `build_projection` maps to `EmptyValueSet`, `EmptyValue`, `DuplicateValue` (the helper treats `other` as a duplicate).
2. Create `config_instruments.rs` with the raw grammar, all deriving `Debug, Clone, PartialEq, Deserialize` and carrying `#[serde(deny_unknown_fields)]`:
   - `ConfigInstrumentSpec { pub name: String, pub kind: ConfigInstrumentKind, pub unit: MetricUnit, #[serde(default)] pub labels: Vec<ConfigLabelSpec>, #[serde(default)] pub buckets: Option<Vec<f64>> }`.
   - `ConfigInstrumentKind { Counter, Histogram }` with `#[serde(rename_all = "snake_case")]`, a `pub fn as_str(self) -> &'static str` returning `"counter"`/`"histogram"`, and a `/// exhaustive-by-contract: kind is the closed counter|histogram contract; gauges are rejected by construction.` note.
   - `MetricUnit { Seconds, Bytes, One }` with serde names `"seconds"`, `"bytes"`, `"1"`, the same exhaustive-by-contract note, `pub fn prometheus_suffix(self) -> &'static str` (`"_seconds"`, `"_bytes"`, `""`) and `pub fn otel_unit(self) -> &'static str` (`"s"`, `"By"`, `"1"`).
   - `ConfigLabelSpec { pub name: String, pub values: Vec<String> }`.
   - `pub const MAX_CONFIG_LABELS: usize = 5;` and `pub const MAX_CONFIG_LABEL_VALUES: usize = 32;`.
3. Add `DeclaredInstrument` with private fields `name: Arc<str>`, `kind: ConfigInstrumentKind`, `unit: MetricUnit`, `labels: BTreeMap<String, Arc<[String]>>`, `buckets: Option<Arc<[f64]>>`; derive `Debug, Clone, PartialEq`; expose `pub fn name(&self) -> &str`, `kind`, `unit`, `label_values(&self, label: &str) -> Option<&[String]>`, `labels(&self) -> impl Iterator<Item = (&str, &[String])>`, `buckets(&self) -> Option<&[f64]>`.
4. Add `DeclaredInstrument::from_specs(specs: Vec<ConfigInstrumentSpec>) -> Result<Vec<DeclaredInstrument>, ConfigInstrumentError>`: validate in this order per entry — name grammar (`^app_[a-z][a-z0-9_]{0,58}$` as a hand-written ASCII check), generated suffix (`_total` first, then `_seconds`, `_bytes`), duplicate name against the accumulated map, duplicate label name within the entry, label count cap, then per label: key grammar/reserved (`route`, `le`, `quantile`, `__*`), value count cap, value-set rule, then buckets: `BucketsOnCounter` when a counter carries a list, else `validate_bucket_list`.
5. Add `pub enum ConfigInstrumentError` (thiserror, `Clone, PartialEq, Eq, #[non_exhaustive]`) with one variant per rule and a Display naming the instrument and, where applicable, the label/value: `InvalidName { name }`, `GeneratedNameSuffix { name, suffix }`, `DuplicateName { name }`, `DuplicateLabelName { instrument, label }`, `InvalidLabelName { instrument, label }`, `ReservedLabelName { instrument, label }`, `TooManyLabels { instrument, count, max }`, `TooManyValues { instrument, label, count, max }`, `EmptyValueSet { instrument, label }`, `EmptyValue { instrument, label }`, `DuplicateValue { instrument, label, value }`, `BucketsOnCounter { instrument }`, `EmptyBucketList { instrument }`, `InvalidBucket { instrument, index, value }`, `BucketsNotIncreasing { instrument, index }`, `TooManyBuckets { instrument, count, max }`.
6. Every new public item carries a `///` doc comment: every variant and field of the two enums and the error type, every pub field of `ConfigInstrumentSpec` and `ConfigLabelSpec`, every accessor and helper, the two constants, and the module itself.
7. In `lib.rs`, add `pub mod config_instruments;` and re-export `ConfigInstrumentError`, `ConfigInstrumentKind`, `ConfigInstrumentSpec`, `ConfigLabelSpec`, `DeclaredInstrument`, `MAX_CONFIG_LABELS`, `MAX_CONFIG_LABEL_VALUES`, `MetricUnit`.

**Tests:** (executable spec — name, arrange, act, assert, command)
- `config_declaration_rejects_a_gauge_kind`: arrange `serde_json::from_value(json!({"name":"app_orders","kind":"gauge","unit":"1"}))` → act deserialize `ConfigInstrumentSpec` → assert `is_err()` whose message contains `unknown variant` and `gauge`. Command: `cargo test -p camel-api config_declaration_rejects_a_gauge_kind`.
- `config_declaration_unit_maps_to_both_backends`: arrange the three units → act `prometheus_suffix()`/`otel_unit()` → assert `("_seconds","s")`, `("_bytes","By")`, `("","1")`. Command: `cargo test -p camel-api config_declaration_unit_maps_to_both_backends`.
- `config_declaration_rejects_empty_value_set`: arrange a spec with `labels = vec![ConfigLabelSpec { name: "channel".into(), values: vec![] }]` → act `from_specs` → assert `Err(EmptyValueSet { instrument: "app_orders", label: "channel" })`. Command: `cargo test -p camel-api config_declaration_rejects_empty_value_set`.
- `config_declaration_rejects_reserved_route_label`: arrange a label named `route` → assert `Err(ReservedLabelName { instrument: "app_orders", label: "route" })`; repeat with `le` and `__x`. Command: `cargo test -p camel-api config_declaration_rejects_reserved_route_label`.
- `config_declaration_rejects_duplicate_label_name`: arrange `labels = vec![{ name: "channel", values: ["web"] }, { name: "channel", values: ["mobile"] }]` → assert `Err(DuplicateLabelName { instrument: "app_orders", label: "channel" })`. Command: `cargo test -p camel-api config_declaration_rejects_duplicate_label_name`.
- `config_declaration_rejects_buckets_on_counter`: arrange `kind: Counter` with `buckets: Some(vec![1.0])` → assert `Err(BucketsOnCounter { instrument })`. Command: `cargo test -p camel-api config_declaration_rejects_buckets_on_counter`.

**Acceptance:**
- `cargo test -p camel-api config_declaration_` passes.
- `cargo clippy -p camel-api --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-unwrap` and `cargo xtask lint-missing-docs-ratchet` exit 0.

- [x] 1.1

### Task 1.2: Collector declaration port, handle storage/replay, and composite forwarding

**Files:**
- `crates/camel-api/src/metrics.rs` (modified)
- `crates/camel-api/src/metrics_tests.rs` (modified)

**Steps:**
1. Add two defaulted methods to `MetricsCollector` with doc comments: `fn declare_instrument(&self, _declaration: &DeclaredInstrument) {}` and `fn declared_instrument(&self, _name: &str) -> Option<DeclaredInstrument> { None }`. The docs state: called at context configure, before routes are added; implementations are called without the handle lock held; the default is a no-op and the default lookup is `None`.
2. In `MetricsHandle`, replace the `members` mutex field with `state: Mutex<HandleState>` where `struct HandleState { members: Vec<Arc<dyn MetricsCollector>>, declarations: BTreeMap<String, DeclaredInstrument>, warned_conflicts: BTreeSet<String> }`. Keep the `ArcSwap<CollectorSlot>` inner and import `BTreeMap`/`BTreeSet` from `std::collections`.
3. Keep the inherent `MetricsHandle::register`: membership push, the inner store, and the declaration snapshot happen under one lock acquisition; release the lock, then replay the snapshot to the new collector. Same-Arc idempotence returns before any replay.
4. Implement `MetricsHandle::declare_instrument` (trait method): under the lock, insert only a new name; a repeat — identical or conflicting — is never forwarded again (first wins; a conflict logs `tracing::warn!` once via `warned_conflicts`). Read the current inner collector under the same lock, release it, then forward the declaration once, only for a newly inserted name.
5. Implement `MetricsHandle::declared_instrument` (trait method): answer from the handle's own map only; never forward to the composed collector.
6. Implement `CompositeMetricsCollector::declare_instrument` as a loop over its members. Do not implement `declared_instrument` on the composite (the default `None` stays).
7. Add a recording test collector (local to `metrics_tests.rs`) implementing `MetricsCollector` with a `Mutex<Vec<DeclaredInstrument>>` for declarations.

**Tests:**
- `handle_stores_and_answers_a_declaration`: arrange a fresh `MetricsHandle` and one declaration → act `declare_instrument` then `declared_instrument("app_orders")` → assert the returned declaration equals the input. Command: `cargo test -p camel-api handle_stores_and_answers_a_declaration`.
- `handle_answers_a_declaration_with_no_collector_registered`: arrange a fresh handle, declare, do not register any collector → assert `declared_instrument` returns `Some`. Command: `cargo test -p camel-api handle_answers_a_declaration_with_no_collector_registered`.
- `handle_replays_declarations_to_a_late_collector`: arrange a handle, declare, then register a recording collector → assert the collector received exactly one copy of the declaration. Command: `cargo test -p camel-api handle_replays_declarations_to_a_late_collector`.
- `handle_keeps_first_declaration_on_conflict`: arrange two different declarations with the same name → act declare both → assert the lookup returns the first, the collector recorded exactly the first declaration (the conflicting second was not forwarded), and an identical repeat leaves the recorded count unchanged. Command: `cargo test -p camel-api handle_keeps_first_declaration_on_conflict`.
- `composite_forwards_instrument_declarations`: arrange a composite over two recording collectors → act `declare_instrument` → assert both recorded it. Command: `cargo test -p camel-api composite_forwards_instrument_declarations`.

**Acceptance:**
- `cargo test -p camel-api` passes (all existing metrics tests included).
- `cargo clippy -p camel-api --all-targets -- -D warnings` exits 0.

- [x] 1.2

### Task 1.3: Step reference form, per-instrument load-time resolution, automatic route label, schema regeneration

**Files:**
- `crates/camel-api/src/user_metrics.rs` (modified)
- `crates/camel-api/src/user_metrics_tests.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/core.rs` (modified)
- `schemas/dsl/route-schema.json` (modified, generated)
- `crates/camel-lint/schema/route-schema.json` (modified, generated)
- `schemas/ts/ProjectedLabel.ts` (modified, generated)

**Steps:**
1. Change `ProjectedLabel.values` to `#[serde(default)] pub values: Option<Vec<String>>` and rewrite its doc: `Some(list)` is an inline declaration (an explicit empty list is `EmptyValueSet`); `None` inherits the value set of the context declaration for the instrument name and is resolved at route load. In `user_metrics_tests.rs`, wrap each existing `values:` expression in `Some(..)` (4 literals: the `projection` closure at ~182, and the three at ~490, ~535, ~557), keep the explicit empty-list case asserting `EmptyValueSet`, and change the omitted-values assertion in the quoted-numeric test (~715) from `Err(EmptyValueSet)` to `Ok`.
2. Add one pending variant to the private `LabelMap`: `PendingProjection { source: LabelSource }`. In `build_projection`, `values: None` builds `PendingProjection`; `values: Some(list)` runs the existing `validate_value_set` path. A literal stays `LabelMap::Constant` (there is no `PendingLiteral`). The sub-instrument `resolve` from step 4 compares a `Constant` against the declared set and returns `ValueNotInDeclaredSet` when it is missing. `LabelMap::resolve` never fails and returns `OTHER_LABEL` for `PendingProjection` as an unreachable guard; that arm cannot be reached after a successful build.
3. Add the `MetricStepError` variants (fields are `String`/`usize` only, so `Eq` stays derivable; doc-comment every field): `InstrumentNotDeclared { instrument }`, `InstrumentRedeclared { instrument }`, `RedeclarationKindMismatch { instrument, declared: String, step: String }`, `MissingLabel { instrument, label }`, `UndeclaredLabel { instrument, label }`, `ValueNotInDeclaredSet { instrument, label, value }`, `RouteLabelMissing { instrument }`. Display texts name the instrument and the remedy (declare under `[observability.metrics] instruments`, or give each label an explicit `values` set).
4. Give `CounterInstrument` and `HistogramInstrument` a `route: Option<Arc<str>>` field. Move the resolution helpers onto each sub-instrument: `fn name(&self) -> &str`, `fn kind(&self) -> ConfigInstrumentKind`, `fn has_pending(&self) -> bool` (true when any label is `PendingProjection`), and `fn resolve(&mut self, declaration: &DeclaredInstrument, route_id: Option<&str>) -> Result<(), MetricStepError>`. `resolve` runs exactly this order for its own kind:
   - kind mismatch → `RedeclarationKindMismatch { declared: declaration.kind().as_str().to_string(), step: self.kind().as_str().to_string() }`;
   - any `Projected { values: Some }` label or (histogram) an explicit `buckets: Some` → `InstrumentRedeclared`;
   - a declared label with no binding in the step → `MissingLabel`;
   - a step label the declaration does not name → `UndeclaredLabel`;
   - `PendingProjection` → `LabelMap::Projected` with the declared values; a `Constant` value not in the declared set → `ValueNotInDeclaredSet`;
   - a histogram keeps its step `value`/`max` and takes no buckets of its own;
   - `route_id` is `None` → `RouteLabelMissing`, otherwise store `Some(route_id.into())`.
5. Change `MetricProcessor::new(instrument, collector, route_id: Option<&str>) -> Result<Self, MetricStepError>`: for each present sub-instrument (a step may carry both `inc` and `record`), look up `collector.declared_instrument(sub.name())` independently. `Some` resolves that sub-instrument and skips `declare_histogram` (the declaration registered the buckets); `None` rejects only that sub-instrument's `has_pending()` with `InstrumentNotDeclared`, otherwise keeps today's inline path and calls `declare_histogram` only for an inline histogram with explicit buckets. `emit` appends `("route", id)` per sub-instrument whose `route` is `Some` (after the declared labels). A combined step therefore resolves each half independently.
6. In `camel-core`'s `CoreCompiler` `BuilderStep::Metric` arm, call `camel_api::user_metrics::MetricProcessor::new(instrument, ctx.rt.metrics(), ctx.route_id)?`.
7. Update the 4 `MetricProcessor::new` call sites in `user_metrics_tests.rs` (`processor_for` at ~454 and the three at ~703, ~745, ~763) to pass `None` and `expect("processor builds")`.
8. Run `cargo xtask schema` and commit the three regenerated files; confirm `ProjectedLabel.values` is nullable in the JSON schema and optional in the TS type.
9. Run `cargo xtask lint-metric-labels`; the two emission calls keep their existing single-line annotations and must not move.

**Tests:**
- `redeclaration_with_a_different_kind_is_a_load_error`: arrange a `DeclaredInstrument` counter `app_orders` in a fake collector whose `declared_instrument` returns it, and a `record` spec with `name: app_orders` and `value: { header: "v", max: 10.0 }` → act `MetricProcessor::new(instrument, collector, Some("r"))` → assert `Err(RedeclarationKindMismatch { instrument: "app_orders", declared: "counter", step: "histogram" })`. Command: `cargo test -p camel-api redeclaration_with_a_different_kind_is_a_load_error`.
- `undeclared_label_value_becomes_other`: arrange a declared label `channel` with `["web","mobile"]`, a reference `inc` with `channel: { header: "channel" }` (no `values`), and a recording collector. To feed the declaration, wrap the recorder in a `MetricsHandle`, call `declare_instrument`, `register` the recorder, and pass the handle plus `route_id = Some("r")` to `MetricProcessor::new`. Process exchanges with header values `web`, `mobile`, `partner`, `""`, and no header → assert the recorded `channel` values are `web`, `mobile`, `other`, `other`, `other`. Command: `cargo test -p camel-api undeclared_label_value_becomes_other`.
- `route_label_is_added_automatically`: arrange the same reference and `route_id = Some("checkout")` → process one exchange → assert the recorded labels contain `("route", "checkout")` and the step never declared it. Command: `cargo test -p camel-api route_label_is_added_automatically`.
- `combined_step_resolves_each_instrument_independently`: arrange a step with `inc` referencing a declared counter and `record` declaring an inline histogram, `route_id = Some("r")` → assert the processor builds; process one exchange → the counter labels contain `("route", "r")` and the histogram labels do not. Command: `cargo test -p camel-api combined_step_resolves_each_instrument_independently`.
- `referencing_an_undeclared_instrument_is_a_load_error`: arrange an empty fake collector and a spec with a projected label without `values` → assert `Err(InstrumentNotDeclared { instrument })`. Command: `cargo test -p camel-api referencing_an_undeclared_instrument_is_a_load_error`.
- `inline_values_on_a_declared_instrument_are_rejected`: arrange the declared counter and an `inc` with `values: ["web"]` → assert `Err(InstrumentRedeclared { instrument })`; then rebuild the same spec with `values: None` → assert `Ok`, proving the reference form is the remedy. Command: `cargo test -p camel-api inline_values_on_a_declared_instrument_are_rejected`.
- `missing_declared_label_binding_is_a_load_error` and `extra_step_label_is_a_load_error`: bind a declared `channel` label on a spec that omits it → `MissingLabel`; bind an undeclared `region` on a spec that has the declared `channel` → `UndeclaredLabel`. Command: `cargo test -p camel-api missing_declared_label_binding_is_a_load_error` / `cargo test -p camel-api extra_step_label_is_a_load_error`.
- `literal_outside_the_declared_set_is_a_load_error`: arrange `channel: web` as a literal with declared `["mobile"]` → assert `ValueNotInDeclaredSet { instrument, label: "channel", value: "web" }`. Command: `cargo test -p camel-api literal_outside_the_declared_set_is_a_load_error`.
- `reference_without_a_route_id_is_a_load_error`: arrange a resolved declaration and `route_id = None` → assert `Err(RouteLabelMissing { instrument })`. Command: `cargo test -p camel-api reference_without_a_route_id_is_a_load_error`.
- `reference_resolves_with_no_backend_registered`: arrange a `MetricsHandle` with one declaration and no registered collector, build the processor with `Some("r")`, process one exchange → assert `Ok(exchange)` and the exchange body is unchanged. Command: `cargo test -p camel-api reference_resolves_with_no_backend_registered`.
- `explicit_empty_values_list_stays_an_empty_value_set`: arrange `values: Some(vec![])` → `from_spec` still returns `EmptyValueSet`. Command: `cargo test -p camel-api explicit_empty_values_list_stays_an_empty_value_set`.

**Acceptance:**
- `cargo test -p camel-api`, `cargo test -p camel-dsl`, `cargo test -p camel-lint`, and `cargo build -p camel-core` pass.
- `cargo xtask schema --check` exits 0.
- `cargo xtask lint-metric-labels` exits 0.
- `cargo fmt --check --all` exits 0.

- [x] 1.3

## camel-core and camel-config

### Task 1.4: Config table, typed error carrier, validation hook, and context wiring

**Files:**
- `crates/camel-api/src/error.rs` (modified)
- `crates/camel-dsl/src/compile.rs` (modified)
- `crates/camel-core/src/shared/observability/domain/config.rs` (modified)
- `crates/camel-core/src/context_tests.rs` (modified, literals only if needed)
- `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs` (modified, full literal)
- `crates/camel-config/src/config.rs` (modified)
- `crates/camel-config/src/config_tests/metrics_instruments_tests.rs` (new)
- `crates/camel-config/src/context_ext.rs` (modified)
- `crates/camel-config/src/lib.rs` (modified, only if a re-export is needed)

**Steps:**
1. Reproduce first: create `config_tests/metrics_instruments_tests.rs` with `metrics_instruments_key_is_unrecognized_today`, writing a temp `Camel.toml` containing `[[observability.metrics.instruments]] name = "app_orders" kind = "counter" unit = "1"` and asserting `CamelConfig::from_file` errors with a message containing `unknown field` and `instruments`. Register the module with `#[path = "config_tests/metrics_instruments_tests.rs"] mod metrics_instruments_tests;`. Run `cargo test -p camel-config metrics_instruments_key_is_unrecognized_today` and capture the pass output (the reproduction proves the key is rejected as unknown today). Then flip the test to assert `is_ok()` and rename it `metrics_instruments_table_loads`.
2. Add `CamelError::ConfigInstrument(#[from] ConfigInstrumentError)` in `error.rs`; add the `Clone` arm, `classify -> "config"`, `variant_name -> "ConfigInstrument"`, and extend the `variant_name_covers_all_variants` table by one case (31 → 32).
3. Add `"ConfigInstrument"` to `camel-dsl/src/compile.rs` `ALL_CAMEL_ERROR_VARIANTS` and `STARTUP_UNMATCHABLE_VARIANTS`, and change all three `31` assertions to `32`: the two in `test_exception_kind_vocabulary_classification_guard` and the one in `all_camel_error_variants_includes_with_cleanup`.
4. `MetricsLeversConfig` has a manual `Deserialize` (no serde derive), so add a plain `pub instruments: Vec<camel_api::config_instruments::ConfigInstrumentSpec>` field with a doc comment; add `#[serde(default)] instruments: Vec<camel_api::config_instruments::ConfigInstrumentSpec>` to its `Raw`; map `instruments: raw.instruments` in `Ok(Self { .. })`; add `instruments: Vec::new()` to `Default`. Update every `MetricsLeversConfig {` literal that does not use `..Default::default()`: in camel-core `shared/observability/domain/config.rs` tests, `lifecycle/adapters/route_controller_tests.rs`, and camel-config `context_ext.rs` (`config_with_lever`).
5. In `config.rs`, add `pub fn metrics_instruments(&self) -> Result<Vec<camel_api::config_instruments::DeclaredInstrument>, CamelError>` that calls `DeclaredInstrument::from_specs(self.observability.metrics.instruments.clone())` and maps the error with `CamelError::from`. Call it from `validate()` so every file load fails before a context is built.
6. In `configure_context_with_beans`, after the Prometheus/OTel/health lifecycle blocks and immediately before `Ok(ctx)`, iterate `config.metrics_instruments()?` and call `ctx.metrics().declare_instrument(&declaration)` for each.
7. Add the config tests with the prescribed names: valid-surface tests load a temp `Camel.toml` through `from_file` and inspect `metrics_instruments()`; rejection tests build `CamelConfig::default()`, assign `observability.metrics.instruments`, and call `validate()` so the typed `CamelError::ConfigInstrument` variant is observable (the loader stringifies it only at the `ConfigError` boundary). Add one `from_file` rejection test that asserts the Display text names the instrument and the rule.

**Tests:** (prescribed names)
- `config_instrument_declares_a_counter_with_a_closed_set`: TOML with `name = "app_orders"`, `kind = "counter"`, `unit = "1"`, `labels = [{ name = "channel", values = ["web", "mobile"] }]` → `from_file` then `metrics_instruments()` returns one counter with unit `One` and `label_values("channel") == Some(["web","mobile"])`. Command: `cargo test -p camel-config config_instrument_declares_a_counter_with_a_closed_set`.
- `config_instrument_declares_a_histogram_with_buckets`: TOML with `kind = "histogram"`, `unit = "bytes"`, `buckets = [1024.0, 10240.0, 102400.0]` → assert `buckets() == Some([1024.0, 10240.0, 102400.0])` and `unit().otel_unit() == "By"`. Command: `cargo test -p camel-config config_instrument_declares_a_histogram_with_buckets`.
- `name_must_use_the_app_prefix_and_must_not_carry_a_unit_suffix`: build five programmatic configs (`orders`, `app_Orders`, `app_orders_seconds`, `app_orders_bytes`, `app_orders_total`) → `validate()` fails with `CamelError::ConfigInstrument(InvalidName)` for the first two and `GeneratedNameSuffix` with the expected suffix for the last three. Command: `cargo test -p camel-config name_must_use_the_app_prefix_and_must_not_carry_a_unit_suffix`.
- `duplicate_name_is_a_load_error`: two programmatic entries with `name = "app_orders"` → `validate()` fails with `CamelError::ConfigInstrument(DuplicateName { name: "app_orders" })`. Command: `cargo test -p camel-config duplicate_name_is_a_load_error`.
- `label_set_and_bucket_caps_are_enforced`: three programmatic configs — six labels, one label with 33 values, a histogram with 21 increasing boundaries → `validate()` fails with `TooManyLabels { count: 6, max: 5 }`, `TooManyValues { count: 33, max: 32 }`, `TooManyBuckets { count: 21, max: 20 }`. Command: `cargo test -p camel-config label_set_and_bucket_caps_are_enforced`.
- `configure_context_declares_instruments_into_the_handle`: arrange `CamelConfig::default()` with one instrument and no exporters → `CamelConfig::configure_context(&config).await` → `ctx.metrics().declared_instrument("app_orders")` is `Some`. Command: `cargo test -p camel-config configure_context_declares_instruments_into_the_handle`.
- `metrics_instruments_table_loads`: the converted reproduction test; a valid table loads through `from_file`. Command: `cargo test -p camel-config metrics_instruments_table_loads`.
- `from_file_rejects_invalid_instruments_with_the_named_message`: a temp TOML with `kind = "counter"` and a `buckets` list → `from_file` returns `Err` whose Display contains `app_orders` and `bucket`. Command: `cargo test -p camel-config from_file_rejects_invalid_instruments_with_the_named_message`.

**Acceptance:**
- `cargo test -p camel-config`, `cargo test -p camel-core --lib`, and `cargo test -p camel-dsl` pass.
- `cargo clippy -p camel-core -p camel-config -p camel-api -p camel-dsl --all-targets -- -D warnings` exits 0.
- The reproduction output is captured in the park report.

- [x] 1.4

## Backends

### Task 1.5: Prometheus eager declared families, generated names, and declared buckets

**Files:**
- `crates/services/camel-prometheus/src/metrics/mod.rs` (modified)
- `crates/services/camel-prometheus/src/metrics/tests.rs` (modified)

**Steps:**
1. Add a `declarations: DashMap<String, Arc<DeclaredFamily>>` keyed by the raw user name, where `enum DeclaredFamily { Counter { cv: CounterVec, keys: Vec<String> }, Histogram { hv: HistogramVec, keys: Vec<String> } }`.
2. Add `fn generated_prom_name(decl: &DeclaredInstrument) -> String`: `normalize_prom_name(decl.name())` + `decl.unit().prometheus_suffix()`, plus `"_total"` for a counter.
3. Implement `declare_instrument`: compute the keys as the declared label names plus `route`, sorted; build `CounterVec::new(Opts::new(generated_name, "User counter"), &key_refs)` or `HistogramVec::new(HistogramOpts::new(generated_name, "User histogram").buckets(decl.buckets().unwrap_or(DEFAULT_BUCKETS)), &key_refs)`; call `registry.register(Box::new(cv.clone()))` / `registry.register(Box::new(hv.clone()))`; store the `DeclaredFamily` on success; on any register `Err` log one warning containing `registration failed` and do not store (the dynamic path then owns the name).
4. In `record_counter`, keep the existing `counter_value_ok` guard first, then look up `declarations.get(name)`: if it is a counter family, sort the label pairs, compare the sorted keys to the stored keys (mismatch → the existing warn/drop path), and call `cv.with_label_values(&values).inc_by(value)`; if the entry is a histogram, warn and drop. The declared path bypasses `max_dynamic_collectors` and the sanitize warning. Otherwise run today's dynamic path unchanged.
5. In `record_histogram`, keep the existing NaN guard first, then do the same with the stored histogram; a declared histogram uses the eager `HistogramVec` and its declared buckets. The dynamic/`declared_buckets` path stays for inline instruments.
6. Add a `gather_string()` test helper if the existing tests do not already gather the registry; otherwise reuse it.

**Tests:**
- `config_counter_generates_unit_suffix_and_total`: arrange a `PrometheusMetrics`, declare a counter `app_orders` with unit `seconds`, record value `1` with labels `channel=web, route=checkout` → gather → assert a line `camel_app_orders_seconds_total{channel="web",route="checkout"} 1`. Command: `cargo test -p camel-prometheus config_counter_generates_unit_suffix_and_total`.
- `config_histogram_generates_unit_suffix_and_uses_declared_buckets`: declare `app_order_value` histogram unit `bytes`, buckets `[1024.0, 10240.0, 102400.0]`, record `2048` with `route=checkout` → gather → assert `camel_app_order_value_bytes_bucket{route="checkout",le="10240"} 1` and no `le="0.001"` line for that family. Command: `cargo test -p camel-prometheus config_histogram_generates_unit_suffix_and_uses_declared_buckets`.
- `dimensionless_config_counter_has_no_unit_suffix`: unit `1` → family `camel_app_orders_total`. Command: `cargo test -p camel-prometheus dimensionless_config_counter_has_no_unit_suffix`.
- `inline_family_cannot_shadow_a_declared_family`: `#[tracing_test::traced_test]`; declare the counter first, call `record_counter("app_orders_total", 1.0, &[])` (the colliding inline name), then call `record_counter("app_orders", 1.0, &[("route", "r")])` on the declared name → assert `logs_contain("registration failed")` and the gathered text contains `camel_app_orders_total{route="r"} 1`. The second record is required because a `CounterVec` with no children is absent from the gathered output. Command: `cargo test -p camel-prometheus inline_family_cannot_shadow_a_declared_family`.
- `declared_family_bypasses_the_dynamic_cap`: `PrometheusMetrics::new().with_max_dynamic_collectors(0)`, declare one instrument, record → assert the declared family exports. Command: `cargo test -p camel-prometheus declared_family_bypasses_the_dynamic_cap`.

**Acceptance:**
- `cargo test -p camel-prometheus` passes.
- `cargo clippy -p camel-prometheus --all-targets -- -D warnings` exits 0.

- [x] 1.5

### Task 1.6: OTel unit metadata and declared buckets through the existing view

**Files:**
- `crates/services/camel-otel/src/metrics.rs` (modified)
- `crates/services/camel-otel/src/metrics_buckets_tests.rs` (modified)

**Steps:**
1. Add `declarations: std::sync::Mutex<BTreeMap<String, DeclaredInstrument>>` keyed by the raw user name.
2. Add `fn declared_unit(&self, name: &str) -> Option<&'static str>`: lock the declarations map, find the raw name, and return `declaration.unit().otel_unit()`.
3. Implement `declare_instrument`: store the declaration (first wins; an identical repeat is silent, a different one warns once); for a histogram with buckets call the existing `declare_histogram(name, buckets)`, which feeds the start-time view snapshot.
4. In `record_counter`, read `declared_unit(name)` before building the instrument: `meter.u64_counter(normalized.clone()).with_unit(unit)`. In `record_histogram`, do the same on `f64_histogram`. The name stays `normalize_otel_name(name)`.
5. In `declare_instrument` itself, after storing a new declaration, check `dyn_counters`/`dyn_histograms` for `normalize_otel_name(name)`. On a hit the instrument already exists: insert `unit:{name}` into the existing `warned` `DashSet` (so the warning fires once, at declaration time, not only when recording) and log one warning. Never rebuild the instrument and never change its unit.
6. Extend `metrics_buckets_tests.rs` helpers to read `metric.unit()` from the exported metric, and use the same provider harness the existing bucket tests use: `#[serial_test::serial]`, build `build_meter_provider(Resource::builder().build(), PeriodicReader::builder(exporter.clone()).build(), metrics.seal_and_snapshot_declared_buckets())`, `global::set_meter_provider(provider.clone())`, `metrics.mark_started()`, then record and `provider.force_flush()`. Declare every instrument before the seal.

**Tests:** Each test uses the step 6 harness: `#[serial_test::serial]`, declare before the seal, install the global provider, `mark_started`, record, flush.
- `config_declaration_exports_unit_and_declared_bounds`: declare `app_order_value` histogram unit `bytes`, buckets `[1024.0, 10240.0, 102400.0]`; build the provider from `seal_and_snapshot_declared_buckets()`; record `2048`; flush → assert the exported `camel.app.order.value` metric has unit `By` and bounds `[1024.0, 10240.0, 102400.0]`. Command: `cargo test -p camel-otel config_declaration_exports_unit_and_declared_bounds`.
- `config_counter_unit_is_exported`: declare a counter unit `seconds`; record once; flush → assert the exported `camel.app.orders` sum metric has unit `s`. Command: `cargo test -p camel-otel config_counter_unit_is_exported`.
- `late_unit_declaration_warns_once`: start the provider and record once to create the instrument, then declare the same name with a different unit → assert `metrics.warned.contains("unit:app_orders")` immediately after the declaration (not after a record), a second identical late declare leaves the `warned` set size unchanged, and the exported unit is still the first one. Command: `cargo test -p camel-otel late_unit_declaration_warns_once`.

**Acceptance:**
- `cargo test -p camel-otel` passes (the existing bucket tests stay green).
- `cargo clippy -p camel-otel --all-targets -- -D warnings` exits 0.

- [x] 1.6

## Proof and docs

### Task 1.7: Both-backends proof for one declaration

**Files:**
- `crates/camel-test/tests/telemetry_emission_proof_test.rs` (modified)

**Steps:**
1. Add `ProofHarness::build_with_declaration(routes_yaml: &str, declaration: DeclaredInstrument)`: same as `build`, but after `ctx.add_lifecycle(OtelCollectorLifecycle)` and before parsing routes, call `ctx.metrics().declare_instrument(&declaration)`. This places the declaration before both the route reference and the OTel provider snapshot.
2. Build the declaration with `DeclaredInstrument::from_specs(vec![ConfigInstrumentSpec { name: "app_order_value".into(), kind: ConfigInstrumentKind::Histogram, unit: MetricUnit::Bytes, labels: vec![ConfigLabelSpec { name: "channel".into(), values: vec!["web".into(), "mobile".into()] }], buckets: Some(vec![1024.0, 10240.0, 102400.0]) }])`.
3. Route YAML: `id: proof-config`, `from: direct:start`, one `metric.record` with `name: app_order_value`, `value: { header: order.value, max: 1000000 }`, and `labels: { channel: { header: order.channel } }` (no `values`).
4. Add a helper to read the OTel metric unit for a name, using `metric.unit()` from `opentelemetry_sdk::metrics::data::Metric`.

**Tests:**
- `one_declaration_reaches_both_backends`: arrange the declared histogram and one exchange with `order.value = 2048`, `order.channel = web` → run → assert Prometheus exposes `camel_app_order_value_bytes_bucket{channel="web",route="proof-config",le="10240"} 1` and no `le="0.001"`; assert the OTel export has `camel.app.order.value` with unit `By`, bounds `[1024.0, 10240.0, 102400.0]`, and one point with attributes `channel=web, route=proof-config`. Command: `cargo test -p camel-test one_declaration_reaches_both_backends`. Expected: fails before Task 1.5/1.6, passes after this task.
- `undeclared_value_reaches_both_backends_as_other`: same harness, one exchange with `order.value = 2048`, `order.channel = partner` → assert the Prometheus line carries `channel="other"` and the OTel point carries `channel=other`; assert neither capture contains `partner`. Command: `cargo test -p camel-test undeclared_value_reaches_both_backends_as_other`.

**Acceptance:**
- `cargo test -p camel-test --test telemetry_emission_proof_test` passes (all existing proofs stay green).
- `cargo clippy -p camel-test --all-targets -- -D warnings` exits 0.
- The captured Prometheus text and OTel metric (name, unit, bounds, attributes) are saved for the park report.

- [x] 1.7

### Task 1.8: Documentation for the context declaration and the reference step

**Files:**
- `docs/src/configuration/schema.md` (modified)
- `docs/src/services/metrics.md` (modified)
- `docs/src/user-telemetry.md` (modified)

**Steps:**
1. In `docs/src/configuration/schema.md`, add `instruments` to the `[observability.metrics]` field table (list, default empty, "context-declared user instruments") and a subsection with a TOML example (counter with two labels, histogram with unit and buckets), the name grammar, the caps, the reserved `route` label, and the generated-suffix rejection.
2. In `docs/src/services/metrics.md`, under "User-defined instruments", add "Context-declared instruments": the config example, the reference step (label projections omit `values`), the `route` auto-label, the undeclared-value-to-`other` rule, the redeclaration/kind-mismatch load errors, the Prometheus naming (`camel_<name>_<unit>_total` / `camel_<name>_<unit>`), the OTel unit/bounds behaviour, and the two caveats: OTel cannot apply a unit/bucket after the provider or instrument exists, and a step-level inline bucket declaration keeps the existing no-replay caveat.
3. In `docs/src/user-telemetry.md`, update "I want declarative instruments" to mention the config surface and show the reference form; update "Known limits" so the fixed-buckets sentence points at both the step `buckets` and the config declaration.
4. Check every new link resolves (the doc-links lint runs in the local sweep).

**Tests:** (doc build, no Rust test)
- `mdbook build docs`: run from the worktree root; expect exit 0.
- `mdbook test docs`: expect exit 0.
- `cargo xtask lint-doc-links`: expect exit 0.

**Acceptance:**
- Both mdbook commands and the doc-links lint exit 0.
- The docs state one declaration feeds both backends and the two caveats above.
- No non-English prose is introduced.

- [x] 1.8
