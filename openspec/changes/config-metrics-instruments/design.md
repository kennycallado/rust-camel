# Design: config-metrics-instruments

## Approach

### The declaration surface

```toml
[observability.metrics]

[[observability.metrics.instruments]]
name = "app_orders"
kind = "counter"
unit = "1"
labels = [
  { name = "channel", values = ["web", "mobile"] },
  { name = "region", values = ["eu", "us"] },
]

[[observability.metrics.instruments]]
name = "app_order_value"
kind = "histogram"
unit = "bytes"
buckets = [1024, 10240, 102400, 1048576]
labels = [{ name = "channel", values = ["web", "mobile"] }]
```

`instruments` is a list, not a map, so a duplicate name is representable and
rejectable. The declaration is the authority for kind, unit, label names, value
sets, and histogram boundaries. The name grammar is
`^app_[a-z][a-z0-9_]{0,58}$`; the `app_` namespace makes a collision with a
`camel_*` family impossible by construction. Max lengths: 5 declared labels
(the automatic `route` label is not counted) and 32 values per label.

### Model and enforcement point

The raw grammar and the resolved model live in
`crates/camel-api/src/config_instruments.rs`:

- `ConfigInstrumentSpec` (`name`, `kind`, `unit`, `labels`, `buckets`) is the
  deserializable grammar, carried by `camel-core`'s `MetricsLeversConfig` as a
  pass-through field.
- `DeclaredInstrument::from_specs(Vec<ConfigInstrumentSpec>)` is the only
  constructor of a resolved declaration. It validates every rule and returns a
  `DeclaredInstrument` with private fields (name, kind, unit, label value sets,
  buckets), so no later code can mutate a set.
- `MetricUnit` is a closed enum (`Seconds`, `Bytes`, `One`) with
  `prometheus_suffix()` (`_seconds`, `_bytes`, ``) and `otel_unit()` (`s`,
  `By`, `1`).
- `ConfigInstrumentError` carries one named variant per rule, Display text
  naming the instrument and, where applicable, the label and value.

`camel-config` calls `from_specs` from `CamelConfig::validate` (so file loads
fail before a context exists) and again in `configure_context_with_beans` (the
programmatic path). The unresolved specs stay in `MetricsLeversConfig`; no
validated state is cached in the config.

### Validation matrix

| Rule | Variant |
|---|---|
| name not `^app_[a-z][a-z0-9_]{0,58}$` | `InvalidName { name }` |
| name ends in `_total`, `_seconds`, `_bytes` | `GeneratedNameSuffix { name, suffix }` |
| same name twice in the list | `DuplicateName { name }` |
| same label name twice in one entry | `DuplicateLabelName { instrument, label }` |
| label name not the metric identifier grammar | `InvalidLabelName { instrument, label }` |
| label is `route`, `le`, `quantile`, or `__*` | `ReservedLabelName { instrument, label }` |
| more than 5 declared labels | `TooManyLabels { instrument, count, max }` |
| more than 32 values on a label | `TooManyValues { instrument, label, count, max }` |
| empty value set | `EmptyValueSet { instrument, label }` |
| empty value, duplicate value, or explicit `other` | `EmptyValue` / `DuplicateValue` |
| `buckets` on a counter | `BucketsOnCounter { instrument }` |
| bucket list: empty / >20 / non-finite or `<= 0` / not increasing | `EmptyBucketList` / `TooManyBuckets` / `InvalidBucket` / `BucketsNotIncreasing` |

One validator, one table: `validate_bucket_list` (bucket rules, shared
`MAX_HISTOGRAM_BUCKETS = 20`), a label-key rule (identifier grammar plus
reserved keys), and a value-set rule (empty set, empty value, duplicate value,
explicit `other`) are `pub(crate)` helpers that return neutral defects.
`MetricInstrument::from_spec` maps them to `MetricStepError` and
`DeclaredInstrument::from_specs` maps them to `ConfigInstrumentError`, so the
step and the config cannot drift. The config rule adds `route` to the reserved
keys; the step rule keeps `le`/`quantile`/`__*`.

The step grammar has no `unit` field, so a unit re-declaration cannot be
written on a step. Requirement 2's four fields map 1:1: kind is the
`inc`/`record` choice (mismatch is `RedeclarationKindMismatch`), labels are the
inline sets (`InstrumentRedeclared` or `MissingLabel`/`UndeclaredLabel`),
buckets are the explicit list (`InstrumentRedeclared`), and a config-level
re-declaration with a different unit is the duplicate-name error.

`CamelError` gains `ConfigInstrument(#[from] ConfigInstrumentError)`
(`classify = "config"`, startup-unmatchable like `UserMetric`), so the named
error survives `CamelConfig::validate`. The `camel-dsl` variant guard gains the
name. `from_file` stringifies it only at the `ConfigError` boundary, and the
named Display text survives.

`MetricsLeversConfig` (camel-core) has a manual `Deserialize` (no serde
derive), so it gains one plain pass-through field:

```rust
pub instruments: Vec<camel_api::config_instruments::ConfigInstrumentSpec>,
```

and its `Deserialize::Raw` gains
`#[serde(default)] instruments: Vec<ConfigInstrumentSpec>` with
`instruments: raw.instruments` in the constructed value. The table's parser
lives in camel-core today; putting the field anywhere else would either
duplicate the levers or require a second `[observability.metrics]` parser. The
field is raw grammar only: no validation, no policy, no new port.

### Collector port: declaration registration

The existing `MetricsCollector` trait gains two defaulted methods (no new
trait, no new port):

```rust
fn declare_instrument(&self, _declaration: &DeclaredInstrument) {}
fn declared_instrument(&self, _name: &str) -> Option<DeclaredInstrument> { None }
```

`MetricsHandle` is the single lookup authority: it stores declarations, and
`declared_instrument` answers from that store only (it does not forward to the
composed collector). A context with no backend registered still resolves every
reference; a bare `NoOpMetrics` is not consulted for declarations. The handle's
collector membership, the inner `ArcSwap` store, and the declaration map sit
behind one mutex, but collector callbacks are never invoked while that mutex is
held: a declaration or a registration takes a snapshot under the lock, releases
it, then calls the collectors. Registration order is: push the member, store
the new inner cell, snapshot the declarations, release, replay the snapshot to
the new collector. A declaration that arrives before the registration is in the
snapshot and is replayed; one that arrives after the inner store is forwarded
through the new composite, so none is lost and none is delivered twice. A
second declaration of the same name keeps the first: identical is silent,
different warns once (the `declare_histogram` conflict rule).
`CompositeMetricsCollector` forwards `declare_instrument` to its members and
does not answer lookups. Backends implement `declare_instrument` for their own
family/metadata state; `declared_instrument` keeps the default `None`
everywhere except the handle. `declare_histogram` is unchanged and still serves
inline step instruments; its existing no-replay caveat stays documented.

### Step/config interaction

The step grammar changes in one field: `ProjectedLabel.values` becomes
`Option<Vec<String>>`.

- `Some(list)` is an inline declaration, exactly today's behaviour. An
  explicit empty list stays `EmptyValueSet` at DSL compile.
- `None` is a reference: the value set comes from a context declaration. This
  is the one semantic change to the existing step: today an omitted `values`
  is `EmptyValueSet` at DSL compile; after this change the same step reaches
  route add and fails with `InstrumentNotDeclared` unless a context
  declaration exists. The `values` doc comment and the existing test asserting
  the old error are updated.

`MetricInstrument::from_spec` stays the only constructor. For `None` it builds
a pending label map (`PendingProjection { source }`); a literal stays
`Constant` and is checked against the declared set during resolution.
`MetricProcessor::new` then performs the load-time resolution, which is the
same enforcement point, one phase later because the declaration only exists
once the context exists. A step may carry both `inc` and `record`; each
present sub-instrument resolves independently by its own name and gets its own
`route` label when it is a reference:

1. For each present sub-instrument, look up its name through the collector
   (`declared_instrument`).
2. Declared: that sub-instrument is a **reference**.
   - An explicit `values` list or an explicit histogram `buckets` list is
     `InstrumentRedeclared`: no silent double declaration.
   - Kind must match (`inc` → counter, `record` → histogram), else
     `RedeclarationKindMismatch`.
   - The step must bind exactly the declared label names; a missing binding is
     `MissingLabel`, an extra one is `UndeclaredLabel`.
   - A literal label value must be in the declared set, else
     `ValueNotInDeclaredSet`. A pending projection is resolved to the declared
     set, so the runtime map can only emit a declared value or `other`.
   - The `route` label is appended with the compiling route id; a reference
     compiled without a route id fails with `RouteLabelMissing`.
   - The declaration already registered the histogram buckets; the processor
     does not declare them again.
3. Not declared: a sub-instrument with any pending projection fails with
   `InstrumentNotDeclared`; an inline sub-instrument keeps today's path and
   gets no automatic `route` label.

`MetricProcessor::new` returns `Result<Self, MetricStepError>`.
`CompilationContext.route_id` already exists, so the core compiler arm passes
it and propagates the error. Every production compile path passes
`Some(route_id)` and the `CompilationContext` derives preserve the parent id
into nested sub-pipelines; only test harnesses pass `None`, so
`RouteLabelMissing` is a fail-closed guard, not a production path. Emission
remains best-effort and exchange state is never touched.

### Both backends, one declaration

`configure_context_with_beans` registers every collector through
`add_lifecycle` first and then calls `ctx.metrics().declare_instrument(...)`
for each validated declaration before returning the context. Routes are added
afterwards, so a reference can resolve and both backends hold the declaration
before the first observation.

Prometheus (`camel-prometheus`): `declare_instrument` creates and registers
the family eagerly, outside the dynamic-collector cap, so a declaration exists
before any observation and can never be dropped by `max_dynamic_collectors`.
The name is `normalize_prom_name(name) + unit.prometheus_suffix() + "_total"`
for a counter and `normalize_prom_name(name) + unit.prometheus_suffix()` for a
histogram; unit `1` adds nothing. The family carries the declared label keys
plus `route`, sorted, and declared buckets feed `HistogramOpts` at creation.
The record path looks up the declaration by raw name first and binds into the
stored family; a key mismatch warns and drops, like the dynamic path. An
inline step whose normalized name equals a declared family (for example an
inline `app_orders_total` counter versus the declared `app_orders` counter)
collides with the already-registered family: the dynamic path takes its
existing `AlreadyReg` tombstone and warning, and the declared family is never
lost. Inline instruments keep the current lazy creation and warnings.

OTel (`camel-otel`): a declarations map stores the unit and, for histograms,
feeds the existing declared-buckets store, so the start-time view applies the
boundaries exactly as it does for the step. At instrument creation the
declared unit becomes `.with_unit(...)` metadata; the name stays the current
`normalize_otel_name` result. A declaration that arrives after the instrument
exists cannot change its unit and warns once.

### Wiring order (verified today, re-checked by the probe)

1. `CamelContextBuilder::build` creates the one `MetricsHandle`.
2. `configure_context_with_beans` adds the Prometheus/OTel lifecycle services;
   `add_lifecycle` registers each collector into the handle.
3. The same function declares the config instruments through the handle, so
   both collectors receive them before routes exist.
4. `camel run` adds routes; `add_route_definition` compiles the reference step
   with `ctx.rt.metrics()` (the same handle), which resolves the declaration.
5. `ctx.start()` starts the exporters; the OTel view snapshot already contains
   the declared boundaries.

## Probes performed during design

- Reproduced the gap: `[observability.metrics] instruments = []` is rejected
  today with `unknown field 'instruments'` by the `deny_unknown_fields` `Raw`
  in `MetricsLeversConfig::deserialize` (camel-core), and the route step has no
  way to inherit a value set.
- Confirmed `add_lifecycle` registers a collector into the shared handle
  (`context.rs:556-570`) and that `ctx.metrics()` returns that same handle.
- Confirmed both backends already receive `declare_histogram` and both key it
  by their normalised name; the OTel view snapshot is sealed at provider
  build.

## Affected crates

- `camel-api`: new `config_instruments` module (grammar, validation, resolved
  model, unit mapping), `user_metrics` (reference field, pending maps,
  processor resolution, new step errors), `metrics.rs` (two defaulted trait
  methods, handle storage/replay, composite forwarding), `error.rs`
  (`ConfigInstrument` variant plus the Clone/classify/variant-name arms and
  test table), `lib.rs` re-exports.
- `camel-core`: `MetricsLeversConfig` pass-through field + `Raw` field;
  compiler arm passes `ctx.route_id` and propagates `MetricProcessor::new`
  errors. Nine `MetricsLeversConfig` literals exist (8 in camel-core, 1 in
  camel-config); the ones without `..Default::default()` gain
  `instruments: Vec::new()`.
- `camel-dsl`: the `CamelError` variant guard gains `ConfigInstrument` (two
  list entries and the startup-unmatchable set); no parsing change.
- `camel-config`: `CamelConfig::metrics_instruments()`, the `validate()` hook,
  the declaration loop in `configure_context_with_beans`, config-load tests.
- `camel-prometheus`: declaration map, generated names, declared buckets.
- `camel-otel`: declaration map, unit metadata, declared buckets via the view.
- `camel-test`: the both-backends proof test.
- `schemas/**` (regenerated `ProjectedLabel` still optional, `values` now
  nullable), `docs/src/**`.

## Architecture boundaries

DSL parses and lowers; `camel-api` owns the declaration contract and every
closed-set rule; `camel-config` turns config into validated declarations and
registers them; services implement the existing port; the runtime injects the
late-bound collector. No component knows about this surface. The closed set is
still enforced before the `MetricsCollector` boundary: the reference resolution
happens in `camel-api` and the collector only ever sees declared literals or
`other`.

## Alternatives considered

- **A separate top-level `[metrics]` table.** Rejected: the mission's
  reproduce probe says the key is rejected as unknown today; a new top-level
  table would be swallowed by `_extra`, not diagnosed, and it would split the
  metric configuration across two root sections.
- **An explicit `instrument:` key on the step.** Rejected: the name already
  identifies the instrument, and a second key would allow two spellings for one
  binding. The absent `values` / absent `buckets` form is the reference.
- **Resolve the reference in the DSL compiler.** Rejected: the DSL compiles
  before a context (and therefore before a collector or a config declaration)
  exists. Resolution at `MetricProcessor::new` is still route load, fails the
  add-route call, and needs no new port.
- **Let the collector do the closed mapping.** Rejected: that moves the
  invariant past the collector boundary and reopens the ADR-0032 hole.
- **A new `MetricsCollector` trait for declarations.** Rejected: the existing
  port is the late-bound seam every backend already implements; two defaulted
  methods keep every custom collector source-compatible.
- **Replay declarations from each backend's own map on lookup.** Rejected: the
  handle is the single registration point and already owns the membership
  list; storing there keeps one answer even with several backends.
