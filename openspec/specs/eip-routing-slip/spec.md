# eip-routing-slip Specification

## Purpose
TBD - created by archiving change routing-slip-hop-cap. Update Purpose after archive.
## Requirements
### Requirement: Routing slip hop cap configuration

The routing slip SHALL carry a maximum hop count on
`RoutingSlipConfig::max_hops` with a public `DEFAULT_MAX_HOPS` constant equal
to 1_000, matching the recipient-list `DEFAULT_MAX_RECIPIENTS` style. The
config SHALL provide a `max_hops(usize)` builder method. The DSL `routing_slip`
step SHALL accept an optional `max_hops` field whose default is derived from
`camel_api::routing_slip::DEFAULT_MAX_HOPS` (one constant, no duplicate
literal) and SHALL propagate it to the compiled step, and the route JSON
schema (both the generated `schemas/dsl/route-schema.json` and the camel-lint
copy) plus the generated TypeScript types SHALL publish the field.

#### Scenario: config default and override

- **GIVEN** a `RoutingSlipConfig` built with `RoutingSlipConfig::new(expr)`
- **WHEN** the config is inspected before and after calling `.max_hops(4)`
- **THEN** the default is `DEFAULT_MAX_HOPS` (1_000) and the override is 4
- **TEST** `routing_slip_default_max_hops_is_1000`,
  `routing_slip_max_hops_builder_overrides_and_debug_lists_field`

#### Scenario: DSL parses max_hops

- **GIVEN** a YAML route with `- routing_slip: { simple: "${body}", max_hops: 4 }`
  and one with `- routing_slip: { simple: "${body}" }`
- **WHEN** each route is parsed and compiled
- **THEN** the first compiles to a declarative routing slip with
  `max_hops == 4` and the second with `max_hops == DEFAULT_MAX_HOPS`
- **TEST** `routing_slip_yaml_max_hops_defaults_and_overrides`

#### Scenario: compiled YAML route override reaches the processor

- **GIVEN** a compiled YAML route registered in a real context with four
  distinct mock endpoints and
  `- routing_slip: { simple: "${header.slip}", max_hops: 4 }`
- **WHEN** an exchange with the five-URI slip `mock:a,mock:b,mock:c,mock:d,mock:e`
  runs, then an exchange with the four-URI slip `mock:a,mock:b,mock:c,mock:d`
- **THEN** the five-URI exchange fails with `ProcessorError` containing
  `Routing slip`, cap 4, count 5, and none of the URI strings, with zero mock
  producer calls; the four-URI exchange succeeds and the mock producer calls
  are exactly `[mock:a, mock:b, mock:c, mock:d]` in order
- **TEST** `routing_slip_yaml_route_max_hops_reaches_processor`

#### Scenario: builder config carries max_hops

- **GIVEN** a `RouteBuilder` using `routing_slip_with_config` with a config
  whose `max_hops` is 7
- **WHEN** the route is built
- **THEN** the resulting routing slip step config has `max_hops == 7`
- **TEST** `routing_slip_with_config_preserves_max_hops`

#### Scenario: route schema publishes max_hops

- **GIVEN** the regenerated route schema and TypeScript types
- **WHEN** `cargo xtask schema --check` runs and `RoutingSlipData` is inspected
- **THEN** it exits 0 and `RoutingSlipData` declares `max_hops` with default
  1000 in the JSON schema and `max_hops: number` in the TS type

### Requirement: Routing slip fails closed above the hop cap

A hop is one non-empty trimmed segment of the resolved slip after splitting on
the configured `uri_delimiter`. Duplicate segments count as separate hops, and
invalid destination segments count as hops. The routing slip processor SHALL
count the hops BEFORE resolving any endpoint URI and BEFORE any endpoint cache
lookup; the over-cap guard runs first, so a cached endpoint cannot bypass it.
When the count exceeds `max_hops`, it SHALL fail with
`CamelError::ProcessorError` whose message names the routing slip, the
configured cap, and the observed hop count, and SHALL NOT include any slip URI
text; no endpoint resolver, cache lookup, or producer call SHALL occur.
When the count is at or below the cap, the existing routing-slip loop SHALL
run unchanged: hops are processed in slip order; a cached endpoint SHALL
bypass the endpoint resolver; when `ignore_invalid_endpoints` is true, an
invalid destination SHALL be skipped without dispatching its producer; when it
is false, the first invalid destination stops the slip with today's error; and
the first producer error stops the slip at that hop.

#### Scenario: five hops with cap four fails with zero resolver calls

- **GIVEN** a routing slip whose expression yields five non-empty URIs and a
  config with `max_hops(4)`
- **WHEN** the service is called
- **THEN** the result is `Err(CamelError::ProcessorError)` containing
  `Routing slip`, the cap `4`, and the count `5`, the message contains none of
  the five URI strings, and the endpoint resolver and producers were called
  zero times
- **TEST** `routing_slip_cap_four_rejects_five_hops_with_zero_resolver_and_producer_calls`

#### Scenario: four hops with cap four succeeds in order

- **GIVEN** a fresh service with a cold endpoint cache, a routing slip with
  four distinct valid URIs `mock:a,mock:b,mock:c,mock:d`, and `max_hops(4)`
- **WHEN** the service is called
- **THEN** it succeeds, the resolver is called once for each of
  `[mock:a, mock:b, mock:c, mock:d]`, and the producers are called in the same
  order exactly once each
- **TEST** `routing_slip_cap_four_accepts_four_hops_in_order`

#### Scenario: empty and whitespace segments do not count

- **GIVEN** a routing slip string with four non-empty URIs and extra empty or
  whitespace-only segments between delimiters, with `max_hops(4)`
- **WHEN** the service is called
- **THEN** it succeeds and only the four non-empty URIs are resolved and called
- **TEST** `routing_slip_empty_and_whitespace_segments_do_not_count`

#### Scenario: invalid destination counts as a hop and cache hits bypass the resolver

- **GIVEN** a routing slip `mock:a,missing:x,mock:a` with
  `ignore_invalid_endpoints(true)` and a resolver that returns a counting
  producer for `mock:a` and `None` for `missing:x`
- **WHEN** the service runs with `max_hops(2)` in one fresh service instance,
  then with `max_hops(3)` in a separate fresh service instance (cold cache)
- **THEN** cap 2 fails with `ProcessorError` naming cap 2 and count 3 with
  zero resolver calls and zero producer calls; cap 3 succeeds with resolver
  calls exactly `[mock:a, missing:x]` and producer calls exactly
  `[mock:a, mock:a]` (the second `mock:a` is a cache hit that bypasses the
  resolver)
- **TEST** `routing_slip_invalid_destination_counts_and_cached_endpoint_reused`

#### Scenario: invalid destination at cap stops without later dispatch

- **GIVEN** a fresh service with `ignore_invalid_endpoints(false)`,
  `max_hops(3)`, and a slip `mock:a,missing:x,mock:b`
- **WHEN** the service is called
- **THEN** it fails with `ProcessorError` containing `Invalid endpoint`;
  resolver calls are `[mock:a, missing:x]`; producer `mock:a` was called once
  and producer `mock:b` was called zero times
- **TEST** `routing_slip_invalid_destination_stops_slip_without_later_dispatch`

#### Scenario: producer error at cap stops without later dispatch

- **GIVEN** a fresh service with a cold endpoint cache, `max_hops(3)`, a slip
  `mock:a,mock:fail,mock:b`, and a resolver that records each resolver call
  and returns recording producers, where the `mock:fail` producer returns the
  sentinel error `CamelError::ProcessorError("sentinel producer failure")`
- **WHEN** the service is called
- **THEN** it fails with `CamelError::ProcessorError` whose message equals
  `sentinel producer failure`; resolver calls are exactly
  `[mock:a, mock:fail]` and producer calls are exactly `[mock:a, mock:fail]`,
  so `mock:b` is neither resolved nor called
- **TEST** `routing_slip_producer_error_stops_slip_without_later_dispatch`

#### Scenario: custom delimiter counting

- **GIVEN** a routing slip with `uri_delimiter("|")` and five `|`-separated
  non-empty URIs with `max_hops(4)`
- **WHEN** the service is called
- **THEN** it fails with `ProcessorError` naming the cap 4 and count 5 with
  zero resolver calls
- **TEST** `routing_slip_custom_delimiter_counts_hops`

#### Scenario: default cap rejects more than the default segment count

- **GIVEN** a routing slip whose expression yields `DEFAULT_MAX_HOPS + 1`
  non-empty URIs and a default config
- **WHEN** the service is called
- **THEN** it fails with `ProcessorError` naming the cap 1000 and the count
  1001 with zero resolver calls
- **TEST** `routing_slip_default_cap_rejects_1001_hops_with_zero_resolver_calls`

#### Scenario: zero cap fails closed for a non-empty slip

- **GIVEN** a routing slip yielding one URI and `max_hops(0)`
- **WHEN** the service is called
- **THEN** it fails with `ProcessorError` naming cap 0 and count 1 with zero
  resolver calls
- **TEST** `routing_slip_zero_cap_rejects_one_hop`

#### Scenario: zero cap accepts an empty slip

- **GIVEN** a routing slip yielding an empty string or only delimiter and
  whitespace segments and `max_hops(0)`
- **WHEN** the service is called
- **THEN** it succeeds and the endpoint resolver is called zero times
- **TEST** `routing_slip_zero_cap_accepts_empty_slip`

