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
`max`), an optional `buckets` list, and optional labels.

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
`inc`/`record` shapes, the label literal/projection/simple forms, the
histogram value source, and the optional `buckets` boundary list. The
camel-lint embedded schema copy SHALL match the generated schema.

#### Scenario: schema publishes the metric step

- **WHEN** `schemas/dsl/route-schema.json` is inspected
- **THEN** a `metric` step definition exists with `inc` and `record` as
  optional instrument properties and the label literal/projection/simple
  forms plus the histogram value source are published
- **AND** the optional `buckets` boundary list is published under the
  `record` instrument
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
SHALL state the `camel_` name prefix, the default histogram buckets, how to
configure buckets, what a `+Inf`-heavy histogram means in practice, when each
backend applies a configured list, the registration-order caveat (a collector
registered after a route is added does not receive that declaration), and the
name-reuse drop/tombstone behaviour.

#### Scenario: docs page carries the example and the argument

- **WHEN** `docs/src/services/metrics.md` is read
- **THEN** it shows a `metric` step example with a projected label, quotes
  the ADR-0032 cardinality rationale, and states the prefix, bucket, and
  name-reuse caveats

### Requirement: Histogram bucket boundaries are configurable per instrument

A `record` declaration SHALL accept an optional `buckets` list of finite,
positive, strictly increasing numbers. The list SHALL define the histogram's
explicit upper boundaries for backends that accept them. An absent `buckets`
field SHALL leave the backend default unchanged, so an existing route keeps
its current boundaries and its current output.

#### Scenario: configured buckets replace the default

- **GIVEN** a `record` declaring
  `buckets: [0.5, 5, 50, 500, 5000, 50000, 500000, 1000000]`
- **WHEN** the route starts against the Prometheus collector and an exchange
  with `order.value = 7` is processed
- **THEN** the exported family carries exactly those `le` boundaries, the
  value 7 increments `le="50"`, and none of the legacy boundaries appear

#### Scenario: default buckets unchanged when unconfigured

- **GIVEN** a `record` with no `buckets` field
- **WHEN** the route starts and observations are recorded
- **THEN** the Prometheus family carries exactly
  `0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1, 2.5, 5, 10`
  and no bucket declaration reaches the collector

#### Scenario: observation above the old ceiling is resolvable

- **GIVEN** a histogram with
  `buckets: [1000, 100000, 1000000]` and an exchange value of `250000`
- **WHEN** the Prometheus exporter is gathered
- **THEN** the `le="1000000"` cumulative count is 1, so the observation is
  attributable to a finite bucket instead of only to `+Inf`

### Requirement: Bucket lists are validated at load

`MetricInstrument::from_spec` SHALL reject an invalid `buckets` list at load
with a distinct `MetricStepError` variant: an explicitly empty list
(`EmptyBucketList`), an element that is not finite and greater than zero
(`InvalidBucket`), a list that is not strictly increasing
(`BucketsNotIncreasing`), and a list longer than
`MAX_HISTOGRAM_BUCKETS = 20` (`TooManyBuckets`). The cap SHALL be 20 because
each series carries one sample per boundary plus count and sum, so the cap
bounds per-series memory and scrape size; the number matches the planned
config instruments surface. A rejected list SHALL fail the route load. It
SHALL NOT fall back to the default list.

#### Scenario: bucket list must be strictly increasing

- **GIVEN** a `record` with `buckets: [1, 5, 5]` or `buckets: [5, 1]`
- **WHEN** the route loads
- **THEN** loading fails with `MetricStepError::BucketsNotIncreasing`, naming
  the instrument and the offending index

#### Scenario: bucket list rejects non-positive and non-finite values

- **GIVEN** a `record` whose `buckets` contains `0`, a negative number, `NaN`,
  or infinity
- **WHEN** the route loads
- **THEN** loading fails with `MetricStepError::InvalidBucket`, naming the
  instrument, the index, and the rejected value

#### Scenario: bucket count is capped

- **GIVEN** a `record` with 21 strictly increasing boundaries, then with 20
- **WHEN** the route loads with each list
- **THEN** the 21-boundary list fails with `MetricStepError::TooManyBuckets`
  naming the count and the cap, and the 20-boundary list is accepted

#### Scenario: explicit empty bucket list is rejected

- **GIVEN** a `record` with `buckets: []`
- **WHEN** the route loads
- **THEN** loading fails with `MetricStepError::EmptyBucketList`; the default
  list is not substituted

### Requirement: Configured bucket boundaries are applied by both collectors

`MetricProcessor` SHALL declare a configured bucket list to the collector
through `MetricsCollector::declare_histogram` when the processor is
constructed, before any exchange is processed. `MetricsHandle` and the
composite collector SHALL forward the declaration. A collector SHALL resolve
the declared boundaries when it creates the histogram family or registers the
provider aggregation, whichever happens at its construction point. For a
duplicated metric name the first declaration SHALL win; an identical
re-declaration SHALL be silent; a later conflicting declaration SHALL emit one
warning and SHALL NOT replace the boundaries already resolved. A declaration
that arrives after the backend can no longer change its aggregation SHALL be
ignored with one warning per instrument; it SHALL NOT be reported as applied.

#### Scenario: the Prometheus family uses the declared boundaries

- **GIVEN** two routes that declare the same histogram name with different
  bucket lists and are added in that order before the context starts
- **WHEN** both routes record observations
- **THEN** the exported family carries the first route's boundaries, adding
  the second route emits one warning, and later observations continue into
  the same family

#### Scenario: the OTel view applies declarations known before the provider is built

- **GIVEN** a route declaring `buckets: [1000, 100000, 1000000]` added before
  the context starts, with the OpenTelemetry collector
- **WHEN** the context starts and the route records an observation of `250000`
- **THEN** the exported histogram carries those boundaries and the observation
  falls in the `1000000` bucket instead of only in `+Inf`

#### Scenario: a declaration after provider construction is not applied

- **GIVEN** a running context whose OpenTelemetry provider is already built,
  and an instrument name that is not in the start-time declarations
- **WHEN** a route with a configured bucket list is added at runtime and
  records an observation
- **THEN** the collector keeps its provider aggregation, emits one warning for
  that instrument, and the route continues normally

#### Scenario: identical re-declaration is silent

- **GIVEN** a route that was already declared with a bucket list and is added
  again with the same list (for example a reload)
- **WHEN** the collector receives the identical declaration
- **THEN** it emits no warning and the registered boundaries are unchanged

