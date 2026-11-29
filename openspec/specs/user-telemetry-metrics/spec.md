# user-telemetry-metrics Specification

## Purpose
The user-defined metrics surface: a route step declares `inc` (counter) and `record` (histogram) instruments with label expressions. Label values are constrained to the instrument's closed set - a declared value or the static `other` - so cardinality is bounded by operator configuration and never by exchange data (ADR-0032). An expression that cannot be proven closed fails at load, and `MetricInstrument::from_spec` is the only constructor, so no runtime path can forward raw text as a label.
## Requirements
### Requirement: Metric step declares counter and histogram instruments

The route DSL SHALL accept a `metric` step carrying an optional `inc`
(counter) instrument and an optional `record` (histogram) instrument, with at
least one present. A counter declaration SHALL carry a `name`, an optional
literal `by` value (default 1), and optional labels. A histogram declaration
SHALL carry a `name`, a bounded `value` source (`header` plus a required
`max`), and optional labels.

#### Scenario: metric step inc declares a counter

- **GIVEN** a route step `metric: { inc: { name: orders_total, labels: { outcome: success } } }`
- **WHEN** the route loads
- **THEN** the compiled step carries a counter instrument named `orders_total`
  with one constant label `outcome=success`, and a processed exchange emits
  exactly one `record_counter("orders_total", 1.0, [("outcome", "success")])`

#### Scenario: metric step record declares a histogram

- **GIVEN** a route step with `record: { name: order_value_usd, value: { header: order.value, max: 1000 } }`
- **WHEN** the route loads and an exchange carries header `order.value = 12.5`
- **THEN** the compiled step carries a histogram instrument named
  `order_value_usd`, and processing emits
  `record_histogram("order_value_usd", 12.5, [])`

#### Scenario: empty metric step is rejected at load

- **GIVEN** a route step `metric: {}` with neither `inc` nor `record`
- **WHEN** the route loads
- **THEN** loading fails with the named error `MetricStepError::InstrumentMissing`
  and no route is installed

### Requirement: Label values resolve to a declared value or `other`

Every emitted label value SHALL be an element of that label's declared value
set or the literal `other`. The mapping SHALL be established when the
instrument is built at load, not at emission time. A label projection SHALL
read exactly one source (`header` or `property`, exact-key lookup) and SHALL
declare a non-empty value set; the emitted set is the declared set plus
`other`. A literal label SHALL declare a single-value set and SHALL NOT be
interpreted as an expression. The runtime SHALL assemble the label vector only
through that mapping, and the public API SHALL expose no constructor that
accepts a raw label vector, so no code path can pass an exchange-derived raw
string as a label value.

#### Scenario: label expression from a header is mapped through the closed set

- **GIVEN** an instrument label declared as
  `header: order.channel, values: [web, mobile]`
- **WHEN** exchanges carry `order.channel` values `web`, `mobile`,
  `partner`, an empty string, and a 10 KB adversarial string
- **THEN** the emitted label values are `web`, `mobile`, `other`, `other`,
  `other` in that order, and no other value ever reaches the collector

#### Scenario: no code path passes a raw string label

- **GIVEN** an instrument with one projected label declaring `[web, mobile]`
- **WHEN** a fixed adversarial corpus of exchange header and property values
  is processed: `web`, `mobile`, `partner`, empty string, `Web`, `web `,
  unicode text, and a 10 KB string
- **THEN** every value observed by the collector belongs to
  `{web, mobile, other}`, and no public API accepts a pre-built raw label
  vector

#### Scenario: label expression resolving to an undeclared value fails at load

- **GIVEN** a label expression `simple: "${header.channel}"`, which can resolve
  to any string
- **WHEN** the route loads
- **THEN** loading fails with the named error `MetricStepError::LabelNotClosed`
  and the message names the instrument and the label

### Requirement: Named load-time validation of the metric step

The metric step SHALL reject invalid declarations at load with a distinct
`MetricStepError` variant: an invalid metric name or label key (both match
`^[a-zA-Z_][a-zA-Z0-9_]*$`), a reserved label key (`le`, `quantile`, or any
key starting with `__`), a projection with zero or two sources, an empty
declared value set, a duplicate declared value (including an explicit
`other`), a histogram `max` that is not finite and greater than zero, and an
empty histogram value header.

#### Scenario: ambiguous projection source is rejected

- **GIVEN** a label with both `header` and `property` set
- **WHEN** the route loads
- **THEN** loading fails with `MetricStepError::AmbiguousSource`

#### Scenario: invalid histogram bound is rejected

- **GIVEN** a histogram `value.max` of zero, a negative number, or infinity
- **WHEN** the route loads
- **THEN** loading fails with `MetricStepError::InvalidMax`

#### Scenario: valid declaration is accepted

- **GIVEN** a metric step whose names and label keys match the metric naming
  grammar and whose declared value sets are non-empty and distinct
- **WHEN** the route loads
- **THEN** loading succeeds and the instrument is built

### Requirement: Histogram observations from exchange data are bounded

The histogram observation SHALL be read from the declared header, clamped to
`[0, max]`, and skipped when the header is missing, not parsable as a number,
NaN, or infinite. A skipped observation SHALL NOT create or advance a series.
The counter increment SHALL be the literal `by` value; exchange data SHALL NOT
raise a counter value.

#### Scenario: observation above the bound clamps

- **GIVEN** a histogram with `max: 1000` and an exchange header value `2500`
- **WHEN** the step processes the exchange
- **THEN** the collector receives value `1000`

#### Scenario: non-numeric observation is skipped

- **GIVEN** a histogram whose header holds `not-a-number`
- **WHEN** the step processes the exchange
- **THEN** the collector receives no histogram record for that exchange and
  the exchange completes successfully

### Requirement: Metric step is published in the DSL schema

The generated DSL JSON schema SHALL publish the `metric` step with its
`inc`/`record` shapes, the label literal/projection/simple forms, and the
histogram value source. The camel-lint embedded schema copy SHALL match the
generated schema.

#### Scenario: schema publishes the metric step

- **WHEN** `schemas/dsl/route-schema.json` is inspected
- **THEN** a `metric` step definition exists with `inc` and `record` as
  optional instrument properties and the label literal/projection/simple
  forms plus the histogram value source are published
- **AND** the at-least-one rule is enforced at load, not expressible in the
  derived schema

### Requirement: Lint recognises the metric emission site

The `lint-metric-labels` gate SHALL accept the two emission calls in the
metric processor (counter and histogram) while each passes an operator-config
metric name and a fully resolved label vector. Each acceptance SHALL be a
single-line `allow-open-label` annotation on the line before the call, with a
bd reference and a stated reason. The lint SHALL still reject the same call
shape when the annotation is absent.

#### Scenario: lint metric labels accepts the declared names

- **GIVEN** the metric processor's counter and histogram emission calls, each
  annotated `// allow-open-label rc-hjw91` with the operator-config reason on
  the preceding line
- **WHEN** `cargo xtask lint-metric-labels` runs over the workspace
- **THEN** it reports no violation for those calls
- **AND** the same snippet without the annotation is reported

### Requirement: User metric documentation states the cardinality boundary

The metrics documentation SHALL contain one section with a worked `metric`
step example and the ADR-0032 cardinality argument (exchange-derived label
values create unbounded series; the closed set prevents that). The section
SHALL state the `camel_` name prefix, the fixed histogram buckets, and the
name-reuse drop/tombstone behaviour.

#### Scenario: docs page carries the example and the argument

- **WHEN** `docs/src/services/metrics.md` is read
- **THEN** it shows a `metric` step example with a projected label, quotes
  the ADR-0032 cardinality rationale, and states the prefix, bucket, and
  name-reuse caveats

