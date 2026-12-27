# component-metrics-emission — delta

## MODIFIED Requirements

### Requirement: Label values are closed sets

Metric label values emitted through `record_counter` and
`record_histogram` SHALL come from one of four closed-set sources: a string
literal; a value derived from `OptionKind::Enum` metadata (ADR-0041); a value
from a load-validated configuration source — an
`observability.metrics.instruments` label declaration, an inline `metric` step
label declaration, or the compiling route id for the automatic `route` label
appended to a context reference, which is a separately proven configuration
source; or a value explicitly allowlisted with a bd reference; an xtask lint
SHALL enforce this workspace-wide.

For a label projection, exchange data only selects a declared token: the
emitted value SHALL be that token or the static `other`. Exchange data SHALL
NOT supply raw label text. The automatic `route` label SHALL be appended to
context references only, from the compiling route id in trusted route
configuration; an exchange header or property named `route` SHALL NOT reach
it, and an inline instrument carries only its declared labels.

The configuration-declared source is enforced at the boundary that owns each
declaration:

- A context declaration (`observability.metrics.instruments`) validates at
  configuration load. `CamelConfig::validate` and
  `CamelConfig::metrics_instruments` return
  `CamelError::ConfigInstrument(ConfigInstrumentError::…)`, and the public
  file and embedded loaders return a `ConfigError::Message` echoing the
  instrument name and rule, as the metrics-configuration requirement "The
  metrics table declares user instruments" specifies. The declaration
  rejects an empty value set, an empty or duplicated value, an explicit
  `other` in a value list, and a duplicate label name.
- An inline `metric` step validates at route load and fails with the named
  `MetricStepError` variant. Its projection value list rejects a duplicate
  value and an explicit `other` through
  `MetricStepError::DuplicateValue { instrument, label, value }`. An inline
  literal `other` is a legal label value. On a context-declared instrument, a
  literal value outside the declared set fails route load with
  `MetricStepError::ValueNotInDeclaredSet`.

The lint SHALL prove a configuration-declared source from the load-validated
declaration, checking both the metric name and every label value. The
automatic `route` label is absent from the declaration, so the lint SHALL
prove it separately: it accepts `route` only when the label is appended from
the compiling route id at the context-reference resolution seam in trusted
route configuration, and rejects a fixture that sources `route` from an
exchange header or property. The lint SHALL keep default-deny for every
expression it cannot prove closed. A `bd` `allow-open-label` annotation stays
a reviewed exception, not evidence that arbitrary strings are closed.
Changing the existing `user_metrics` emission sites from annotated acceptance
to unannotated acceptance belongs to the follow-up that modifies the
`user-telemetry-metrics` lint requirement; this delta keeps their current
annotation contract.

#### Scenario: lint rejects raw label value

- **WHEN** a label value is a raw runtime string (path, status,
  hostname) without an allow annotation
- **THEN** `cargo xtask lint-metric-labels` fails citing the site

#### Scenario: literal passes

- **WHEN** a label value is a string literal
- **THEN** the lint passes

#### Scenario: enforcement scope

- **WHEN** the lint walks the workspace
- **THEN** it enforces `record_counter`, `record_histogram`,
  `record_component_operation`, and `increment_retry_attempt` label
  positions; the `increment_errors` route-label position stays outside
  enforcement (route ids are user-defined by design — follow-up work
  audits its bounded sets separately)

#### Scenario: configuration-declared closed set is proven by fixtures

- **Given** lint fixtures: (a) a call passing a metric name and a label
  vector drawn from a load-validated declaration whose values are limited to
  the declared tokens plus `other`, (b) a context-reference call whose
  labels include the automatic `route` appended from the compiling route id,
  and (c) a call passing a raw exchange expression
- **When** `cargo xtask lint-metric-labels` runs
- **Then** fixtures (a) and (b), including `route`, pass without an
  `allow-open-label` annotation, fixture (c) fails citing the site, and the
  existing `user_metrics` emission sites keep their current annotation
  contract

#### Scenario: exchange-sourced route label fails the lint

- **Given** a lint fixture whose `route` label value is read from an
  exchange header or property rather than the compiling route id
- **When** `cargo xtask lint-metric-labels` runs
- **Then** the fixture fails citing the site, because the lint proves the
  automatic `route` label only from the compiling route id at the
  context-reference resolution seam

#### Scenario: invalid declaration never becomes a closed-set source

- **When** a context declaration carries an empty value set, a duplicated or
  empty value, an explicit `other`, or a duplicate label name
- **Then** `CamelConfig::validate` returns the named `ConfigInstrumentError`
  variant, the public loader's `ConfigError` message echoes the instrument
  and rule, no instrument is built, and no emission site can cite that
  declaration as a closed-set source
- **And** when an inline projection value list carries a duplicate value or an
  explicit `other`, route load fails with
  `MetricStepError::DuplicateValue { instrument, label, value }`

#### Scenario: exchange selects a declared token or other, never raw text

- **Given** a declared label `channel` with `{web, mobile}` and a referencing
  step binding `channel` to `header: order.channel`
- **When** exchanges carry `web`, `partner`, an empty string, and a 10 KB
  string
- **Then** the emitted label values are `web`, `other`, `other`, `other`, and
  no raw exchange string reaches the collector

#### Scenario: inline literal other is legal and an undeclared literal fails

- **Given** an inline step with the literal label `outcome = "other"` and a
  context reference step with the literal label `channel = "partner"` on a
  declaration whose set is `{web, mobile}`
- **When** each route loads
- **Then** the inline route loads and emits `outcome = "other"`, and the
  context reference route fails route load with
  `MetricStepError::ValueNotInDeclaredSet` naming the instrument, the label,
  and the value

#### Scenario: automatic route label comes from configuration

- **Given** a route `id = "checkout"` with a step referencing the
  context-declared `app_orders` counter, an exchange carrying a header
  `route = "evil"`, and a second route with an inline instrument
- **When** each step records
- **Then** the referencing step carries `route = "checkout"` from the
  compiling route id, `evil` never appears as a label value, and the inline
  instrument carries no automatic `route` label
