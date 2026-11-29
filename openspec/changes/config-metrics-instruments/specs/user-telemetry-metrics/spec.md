# user-telemetry-metrics — delta

## ADDED Requirements

### Requirement: Context configuration declares user instruments

The context configuration SHALL accept an `observability.metrics.instruments`
list. Each declaration SHALL carry a `name`, a `kind` (`counter` or
`histogram`; no gauge is expressible), a `unit` from the closed set `seconds`,
`bytes`, `1`, and a list of label declarations, each a label name plus its
declared value set. A histogram declaration SHALL accept an optional `buckets`
list. The declaration SHALL be fixed at context load: every value the
instrument may emit is enumerated in it, and exchange data SHALL NOT extend
that set. An absent or empty list SHALL declare no instruments.

#### Scenario: config instrument declares a counter with a closed set

- **GIVEN** an `observability.metrics.instruments` entry declaring
  `name = "app_orders"`, `kind = "counter"`, `unit = "1"`, and a label
  `channel` with values `[web, mobile]`
- **WHEN** the context configuration loads
- **THEN** the validated declaration carries a counter kind, the dimensionless
  unit, and exactly the label `channel` with the value set `{web, mobile}`

#### Scenario: config instrument declares a histogram with buckets

- **GIVEN** an entry declaring `name = "app_order_value"`,
  `kind = "histogram"`, `unit = "bytes"`, and
  `buckets = [1024, 10240, 102400]`
- **WHEN** the context configuration loads
- **THEN** the validated declaration carries those boundaries in that order

#### Scenario: a gauge is not expressible

- **GIVEN** an entry declaring `kind = "gauge"`
- **WHEN** the context configuration loads
- **THEN** load fails because `kind` is not one of `counter` or `histogram`

### Requirement: Context instrument declarations are validated at load

The context declaration SHALL reject every invalid declaration at load with a
named error that identifies the instrument and, where applicable, the label or
value: a name outside `^app_[a-z][a-z0-9_]{0,58}$`, a name ending in a
generated suffix (`_seconds`, `_bytes`, or `_total`), a duplicate name, a
label name outside the metric identifier grammar, a reserved label name
(`route`, `le`, `quantile`, or any `__*`), more than five declared labels,
more than 32 values on one label, an empty value set, an empty value, a
duplicated value or an explicit `other`, a `buckets` list on a counter, and
the bucket rules (non-empty, at most 20, finite and positive, strictly
increasing). A rejected declaration SHALL fail the configuration load; no
context SHALL be built and no partial declaration SHALL reach a collector.
Because the step grammar has no `unit` field, a config-level re-declaration of
a name with a different unit, kind, labels, or buckets SHALL surface as the
duplicate-name error; on a step, the same conflicts surface as the named
redeclaration errors below.

#### Scenario: name must use the app prefix and must not carry a unit suffix

- **GIVEN** declarations named `orders`, `app_Orders`, `app_orders_seconds`,
  `app_orders_bytes`, and `app_orders_total`
- **WHEN** the context configuration loads
- **THEN** each fails with a named error that echoes the rejected name and the
  rule it broke

#### Scenario: duplicate name is a load error

- **GIVEN** two entries with the same `name = "app_orders"`
- **WHEN** the context configuration loads
- **THEN** load fails with the named duplicate-name error for `app_orders`

#### Scenario: label set and bucket caps are enforced

- **GIVEN** an entry with six declared labels, a label with 33 values, and a
  histogram with 21 strictly increasing boundaries
- **WHEN** the context configuration loads
- **THEN** each fails with its named cap error naming the instrument, the
  count, and the cap

#### Scenario: empty value set is rejected

- **GIVEN** a declaration whose label carries `values = []`
- **WHEN** the context configuration loads
- **THEN** load fails with the named empty-value-set error naming the
  instrument and the label

#### Scenario: buckets on a counter are rejected

- **GIVEN** a declaration with `kind = "counter"` and a `buckets` list
- **WHEN** the context configuration loads
- **THEN** load fails with the named buckets-on-counter error

### Requirement: A metric step references a context-declared instrument by name

A route `metric` step whose instrument name matches a context declaration
SHALL be a reference to that declaration. The step SHALL bind each declared
label to exactly one source and SHALL NOT restate the declaration: an explicit
`values` list or an explicit histogram `buckets` list on a context-declared
name SHALL fail the route load. The emitted label set SHALL be the declared
set; a value outside it SHALL become `other`; the label `route` SHALL be added
automatically with the compiling route id and SHALL NOT be declarable in the
configuration. A reference with a different kind than the declaration SHALL
fail the route load, as SHALL a missing label binding, an undeclared label
binding, a literal value outside the declared set, and a name with no context
declaration. A histogram reference SHALL take its boundaries from the
declaration and keep the step's bounded `value` source as the observation
source. No silent double declaration SHALL exist.

#### Scenario: redeclaration with a different kind is a load error

- **GIVEN** a context declaration with `name = "app_orders"` and
  `kind = "counter"` and a route step
  `record: { name: app_orders, value: { header: order.value, max: 10 } }`
- **WHEN** the route loads
- **THEN** loading fails with the named kind-mismatch error naming
  `app_orders`, the declared kind, and the step kind, and no route is installed

#### Scenario: an inline declaration of a context name is a load error

- **GIVEN** a context-declared `app_orders` counter and a step
  `inc: { name: app_orders, labels: { channel: { header: c, values: [web] } } }`
- **WHEN** the route loads
- **THEN** loading fails with the named redeclaration error; removing the
  `values` list turns the same step into a valid reference

#### Scenario: a reference with no declaration is a load error

- **GIVEN** a step declaring a projected label without `values` and no
  context declaration for the instrument name
- **WHEN** the route loads
- **THEN** loading fails with the named undeclared-instrument error and no
  route is installed

#### Scenario: undeclared label value becomes other

- **GIVEN** a context-declared label `channel` with `{web, mobile}` and a
  referencing step binding `channel` to `header: order.channel`
- **WHEN** exchanges carry `web`, `partner`, an empty string, and no header
- **THEN** the emitted label values are `web`, `other`, `other`, `other` and no
  other value reaches the collector

#### Scenario: route label is added automatically

- **GIVEN** a route `id = "checkout"` with a step referencing the
  context-declared `app_orders` counter
- **WHEN** the route processes an exchange
- **THEN** every emitted value carries `route = "checkout"` in addition to the
  declared labels, and the step did not declare that label

#### Scenario: a reference resolves with no backend registered

- **GIVEN** a context declaration and a context with no Prometheus or OTel
  collector registered
- **WHEN** a route referencing the declared instrument is added and processes
  an exchange
- **THEN** the route loads and processes normally; the declaration is resolved
  by the context's metrics handle and the absent backend is a no-op

### Requirement: One context declaration reaches both metric backends

The context declaration SHALL be registered with every collector before
routes are added. Prometheus SHALL expose a declared counter as
`camel_<name>_<unit-suffix>_total` and a declared histogram as
`camel_<name>_<unit-suffix>`, omitting the unit suffix for unit `1`, and SHALL
register the declared histogram boundaries at declaration. OpenTelemetry SHALL
keep the declared unit as instrument metadata and SHALL apply the declared
boundaries through a meter-provider view. One declaration SHALL feed both
backends with the same instrument identity, labels, and boundaries.

#### Scenario: one declaration reaches both backends

- **GIVEN** one context declaration `name = "app_order_value"`,
  `kind = "histogram"`, `unit = "bytes"`,
  `buckets = [1024, 10240, 102400]`, and one referencing route step
- **WHEN** the context starts and the route records the observation `2048`
- **THEN** the Prometheus capture carries
  `camel_app_order_value_bytes_bucket{le="10240"} 1` and no legacy boundary,
  the OTel capture carries the instrument with unit `By` and bounds
  `[1024, 10240, 102400]`, and both data points carry the same declared labels

#### Scenario: the unit suffix is generated for counters and histograms

- **GIVEN** a counter declared with `unit = "seconds"` and a histogram
  declared with `unit = "bytes"`
- **WHEN** each records an observation against Prometheus
- **THEN** the families are `camel_<name>_seconds_total` and
  `camel_<name>_bytes`, and the dimensionless unit `1` generates no suffix

#### Scenario: a value outside the declared set never reaches either backend

- **GIVEN** a declared label `channel` with `{web, mobile}` and a referencing
  step
- **WHEN** an exchange carries `partner`
- **THEN** both backend captures contain `channel = "other"` and neither
  contains `partner`

#### Scenario: an inline family cannot shadow a declared family

- **GIVEN** a declared counter `app_orders` (Prometheus family
  `camel_app_orders_total`) and an inline step whose normalized name is the
  same family name
- **WHEN** the declared family is registered first and the inline step records
- **THEN** the declared family still exists with the declared label keys plus
  `route`, and the inline step takes the existing registration-collision
  warning instead of replacing or tombstoning the declaration

## MODIFIED Requirements

### Requirement: Label values resolve to a declared value or `other`

Every emitted label value SHALL be an element of that label's declared value
set or the literal `other`. The mapping SHALL be established when the
instrument is built at load, not at emission time. A label projection SHALL
read exactly one source (`header` or `property`, exact-key lookup) and SHALL
either declare a non-empty value set or inherit the value set of a context
declaration for its instrument; the emitted set is the declared set plus
`other`. A literal label SHALL declare a single-value set and SHALL NOT be
interpreted as an expression, except that a literal on a context-declared
instrument SHALL be accepted only when it is an element of the declared set.
The runtime SHALL assemble the label vector only through that mapping, and the
public API SHALL expose no constructor that accepts a raw label vector, so no
code path can pass an exchange-derived raw string as a label value.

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

#### Scenario: a projection without a value set inherits the context declaration

- **GIVEN** a context-declared label `channel` with `{web, mobile}` and a
  route projection `{ header: order.channel }` with no `values`
- **WHEN** exchanges carry `web`, `mobile`, `partner`, and a missing header
- **THEN** the emitted label values are `web`, `mobile`, `other`, `other`, and
  no raw exchange string reaches the collector
