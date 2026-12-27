# metrics-configuration — delta

## ADDED Requirements

### Requirement: The metrics table declares user instruments

The `[observability.metrics]` table SHALL accept an `instruments` array of
tables, absent or empty by default. Each entry SHALL declare `name`, `kind`
(`counter` or `histogram`; a gauge is not expressible), `unit` (`seconds`,
`bytes`, or `1`), an optional `labels` array of `{ name, values }` tables,
and an optional histogram `buckets` list. The declaration SHALL be fixed at
configuration load and SHALL be the authority for instrument kind, unit,
label names, label value sets, and histogram boundaries. A route `metric`
step references a declared name by name.

- `name` SHALL match `^app_[a-z][a-z0-9_]{0,58}$`, SHALL NOT end in a
  generated suffix (`_seconds`, `_bytes`, `_total`), and SHALL be unique.
- A label name SHALL match `^[a-zA-Z_][a-zA-Z0-9_]*$`, SHALL NOT be
  `route`, `le`, `quantile`, or start with `__`, and SHALL be unique within an
  instrument. An entry SHALL declare at most five labels, each label at most
  32 values. A value set SHALL be non-empty and SHALL NOT contain an empty
  string, a duplicate, or an explicit `other`.
- `buckets` SHALL be absent on a counter. A histogram list SHALL be
  non-empty, at most 20 entries, finite, positive, and strictly increasing.
- The declaration is validated at two boundaries. `CamelConfig::validate` and
  `CamelConfig::metrics_instruments` return
  `CamelError::ConfigInstrument(ConfigInstrumentError::…)` carrying the typed
  variant and its fields. The public file and embedded loaders convert a
  validation failure into a `ConfigError::Message` that echoes the instrument
  name and the broken rule. Tests at the validation boundary assert the exact
  variant and its fields; tests at the public loader assert the diagnostic
  text. An invalid declaration SHALL fail configuration load before any
  context is built, and no partial declaration SHALL reach a collector. A
  malformed value that cannot deserialize, such as an unknown `kind`, fails
  at deserialization before validation with an error naming the accepted
  values.
- The list SHALL replace as an array under the loader layering rule: a
  selected profile replaces the default array, and the main file replaces an
  included array when both declare `instruments`. An included array survives
  when the main file declares none.
- Resolved declarations SHALL be registered on the context metrics handle
  before routes are added.

#### Scenario: counter and histogram declarations load

- **When** `[[observability.metrics.instruments]]` declares `name =
  "app_orders"`, `kind = "counter"`, `unit = "1"`, and
  `labels = [{ name = "channel", values = ["web", "mobile"] }]`, and a second
  entry declares `name = "app_order_value"`, `kind = "histogram"`, `unit =
  "bytes"`, and `buckets = [1024.0, 10240.0, 102400.0]`
- **Then** both declarations validate, carry their kind, unit, declared value
  set, and boundaries, and register on the context metrics handle before any
  route is added

#### Scenario: invalid instrument names are rejected at load

- **When** declarations use the names `"orders"` and `"app_Orders"`, the names
  `"app_orders_seconds"`, `"app_orders_bytes"`, and `"app_orders_total"`, or
  the name `"app_orders"` twice
- **Then** `CamelConfig::validate` returns
  `CamelError::ConfigInstrument(ConfigInstrumentError::InvalidName { name })`
  for each first group, `GeneratedNameSuffix { name, suffix }` for each
  suffixed name, and `DuplicateName { name }` for the repeat
- **And** `CamelConfig::from_file` returns a `ConfigError` whose message
  echoes the rejected name and the broken rule

#### Scenario: gauge kind is not expressible

- **When** an entry declares `kind = "gauge"`
- **Then** configuration load fails at deserialization before validation with
  an error naming the accepted `kind` values `counter` and `histogram`

#### Scenario: caps and value-set rules carry their fields

- **When** an entry declares six labels, a label with 33 values, an empty
  value set, a duplicated value, an explicit `other`, two labels named
  `channel`, a histogram with 21 boundaries, or a counter with a `buckets`
  list
- **Then** `CamelConfig::validate` returns, respectively,
  `TooManyLabels { instrument, count: 6, max: 5 }`, `TooManyValues
  { instrument, label, count: 33, max: 32 }`, `EmptyValueSet { instrument,
  label }`, `DuplicateValue { instrument, label, value }`, `DuplicateValue
  { instrument, label, value: "other" }`, `DuplicateLabelName { instrument,
  label: "channel" }`, `TooManyBuckets { instrument, count: 21, max: 20 }`,
  and `BucketsOnCounter { instrument }`

#### Scenario: profile replaces the default instruments array

- **When** the default configuration declares `app_orders` and the selected
  profile declares `instruments` with only `app_order_value`
- **Then** the effective list is exactly `[app_order_value]`, because the
  selected profile's array replaces the default array

#### Scenario: main file replaces an included instruments array

- **When** an included file declares `instruments` with `app_orders` and the
  main file declares `instruments` with `app_order_value`
- **Then** the effective list is exactly `[app_order_value]`, because the
  main source overrides an included array

#### Scenario: included instruments array survives without a main override

- **When** an included file declares `instruments` with `app_orders` and the
  main file declares no `instruments` key
- **Then** the effective list is exactly `[app_orders]`

## MODIFIED Requirements

### Requirement: Metrics enablement independent of tracing

The system SHALL provide an `[observability.metrics]` configuration table
whose `enabled` switch gates metric emission independently of
`[observability.tracer]` enabled; `tracer.enabled` gates spans ONLY.

The `enabled` switch and the per-family levers govern only the three gated
built-in families (exchange count, duration, and component operations); the
error family is never gated, and ungated built-ins (build info, uptime, and
route state) keep their existing behaviour (the engine-family gates are
ADR-0066 Decision 5). Context-declared user instruments are not one of those families
and this requirement adds no gate to a `metric` step: a step records through
the shared metrics handle whether or not `enabled` is true, and its
declaration registers regardless. The scenarios below name the four engine
families under test.

#### Scenario: metrics on, tracer off

- **WHEN** `[observability.metrics] enabled = true` and
  `[observability.tracer] enabled = false` with prometheus on
- **THEN** metric families are exported and no spans are created

#### Scenario: metrics off, tracer on

- **WHEN** `[observability.metrics] enabled = false` and
  `[observability.tracer] enabled = true` on a fixture route with no user
  metric steps that processes one exchange failing with a processor error, which increments
  `camel_errors_total`, with prometheus on
- **THEN** `camel_errors_total` still exports, `camel_exchanges_total`,
  `camel_exchange_duration_seconds`, and the component-operations family do
  not export, spans are created, and the ungated built-ins keep their
  existing behaviour

#### Scenario: declared user instruments still record with the switch off

- **Given** `[observability.metrics] enabled = false` with `exchange = true`,
  `duration = true`, and `components = true` for a component the route
  exercises, `[observability.tracer] enabled = true`, a context-declared
  `app_orders` counter, a referencing `metric` step, and one recording
  collector attached to the context metrics handle
- **When** the route processes one exchange
- **Then** the same collector receives the declared counter record with its
  declared labels plus `route = <route_id>`, receives no
  `camel_exchanges_total`, `camel_exchange_duration_seconds`, or
  component-operations record for that exchange, and the component lever is
  proven active because it is configured and exercised
