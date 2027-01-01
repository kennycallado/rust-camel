# Design: routing-slip-hop-cap

## Probes (worktree at 4ac2245ad)

- Recipient-list cap style (`crates/camel-api/src/recipient_list.rs:10-24`):
  `pub const DEFAULT_MAX_RECIPIENTS: usize = 1_000`, field
  `max_recipients: usize`, config builder `max_recipients(usize)`, zero cap
  rejected by `validate()`. Processor truncates with `.take(cap)` before
  resolution (`crates/camel-processor/src/recipient_list.rs:61-67`).
- Dynamic router style (`crates/camel-api/src/dynamic_router.rs:11,22,42`):
  `max_iterations: usize` default `1000`, builder `max_iterations(usize)`.
  Processor fails closed with
  `ProcessorError("Dynamic router exceeded max iterations ({})")`
  (`crates/camel-processor/src/dynamic_router.rs:55-60`). A routing slip must
  NOT truncate; it fails closed like the dynamic router on the over-cap path.
- Routing slip loop (`crates/camel-processor/src/routing_slip.rs:56-71`) splits
  on `config.uri_delimiter`, trims, skips empty, resolves and calls each URI.
  Counting non-empty trimmed segments with `.filter(!is_empty).count()` before
  the loop is allocation-free and precedes every `pipeline.resolve` call.
- DSL chain: `RoutingSlipData` (`crates/camel-dsl/src/route_ast.rs:3211`,
  serde `deny_unknown_fields`, `schemars::JsonSchema`, `ts_rs::TS`) →
  `yaml.rs:1975` → `RoutingSlipStepDef` (`model.rs:537`) → `compile.rs:1831`
  → `camel_core::route::BuilderStep::DeclarativeRoutingSlip`
  (`crates/camel-core/src/lifecycle/application/route_definition.rs:241`) →
  compiler arm `crates/camel-core/src/lifecycle/adapters/step_compilers/routing.rs:116-146`
  builds `RoutingSlipConfig`. `DeclarativeDynamicRouter` + `max_iterations` is
  the byte-for-byte precedent through the same files.
- Schema source: `RouteDslRoute` AST with `schemars` + `ts-rs`; `cargo xtask
  schema` regenerates `schemas/dsl/route-schema.json`, `schemas/ts/*.ts`, and
  syncs `crates/camel-lint/schema/route-schema.json`; `--check` is
  non-mutating. Adding `max_hops: usize` with `#[serde(default =
  "default_max_hops")]` adds a required-free JSON property default 1000 and a
  `max_hops: number` TS field; no new TS-exported type.
- Debug assertions to update: `route_definition.rs:1649` (RoutingSlip config
  Debug string) and `:1861-1868` (DeclarativeRoutingSlip Debug string). Fixture
  literals in camel-core listed in Amendment 1. `camel-dsl` tests at
  `compile.rs:6280,7001` and `parity_tests.rs` must also carry the field.
- No canonical `eip-routing-slip` capability exists (`eip-splitter`,
  `eip-wire-tap`, `eip-aggregator`, `eip-cache`, `eip-idempotency` exist). The
  delta adds a new `eip-routing-slip` capability; canonical specs are not
  edited.
- Builder exposure: `RouteBuilder` has only `routing_slip` and
  `routing_slip_with_config` (`crates/camel-builder/src/lib.rs:980-987`),
  matching `dynamic_router*`. `max_hops` is a `RoutingSlipConfig` builder
  method; the RouteBuilder test uses `routing_slip_with_config`.

## Approach

`camel-api`: add `pub const DEFAULT_MAX_HOPS: usize = 1_000`; add
`pub max_hops: usize` to `RoutingSlipConfig` (default `DEFAULT_MAX_HOPS`),
`max_hops(mut self, cap: usize) -> Self`, include it in `Debug`.

`camel-processor`: define one hop as one non-empty trimmed segment of the
resolved slip split on `config.uri_delimiter`. Duplicate URIs and invalid
destinations each count as a hop. In `RoutingSlipService::call`, after
resolving the slip string and before the loop, count the non-empty trimmed
segments. This guard runs before any `pipeline.resolve` call, hence before any
endpoint cache lookup. If `count > config.max_hops`, return
`CamelError::ProcessorError(format!("Routing slip exceeded max hops ({}): slip contained {} URIs", config.max_hops, count))`.
The message names routing slip, cap, and count, and omits all slip URI text.
When the count is within the cap, the existing loop is unchanged: a cached
endpoint bypasses the resolver (`EndpointPipelineService::resolve` cache hit),
`ignore_invalid_endpoints(true)` skips an unresolved destination without
dispatch, `ignore_invalid_endpoints(false)` errors at the first invalid
destination, and the first producer error stops the slip at that hop.
`max_hops == 0` fails closed for any slip with one or more hops and
accepts an empty or all-empty-segment slip (count 0). No separate validate
call, so `RoutingSlipService::new` stays infallible.

`camel-dsl`: add `#[serde(default = "default_max_hops")] pub max_hops: usize`
to `RoutingSlipData`. `default_max_hops()` returns the single source
`camel_api::routing_slip::DEFAULT_MAX_HOPS` (imported; no duplicate 1_000
literal). Add `pub max_hops: usize` to `RoutingSlipStepDef`, copy it in
`yaml.rs` and `compile.rs`, and pass it into
`BuilderStep::DeclarativeRoutingSlip`.

`camel-core` (Amendment 1 plumbing only): add `max_hops: usize` to
`BuilderStep::DeclarativeRoutingSlip`, pass `.max_hops(max_hops)` in the
compiler arm, add `max_hops` at fixture sites, and update the two Debug
strings.

`camel-builder`: fixture/test only (assert `routing_slip_with_config` carries
`max_hops`); no new RouteBuilder method.

Schema: run `cargo xtask schema`, commit regenerated JSON + TS + lint copy.

## Acceptance tests (named)

- `camel-api/src/routing_slip.rs`:
  `routing_slip_default_max_hops_is_1000`,
  `routing_slip_max_hops_builder_overrides_and_debug_lists_field`.
- `camel-processor/src/routing_slip.rs`:
  `routing_slip_cap_four_rejects_five_hops_with_zero_resolver_and_producer_calls`
  (error contains `Routing slip`, `4`, `5`; omits every URI),
  `routing_slip_cap_four_accepts_four_hops_in_order` (fresh service, cold
  cache, four distinct URIs: resolver called once per URI in order, producers
  called once each in order),
  `routing_slip_default_cap_rejects_1001_hops_with_zero_resolver_calls`,
  `routing_slip_empty_and_whitespace_segments_do_not_count`,
  `routing_slip_invalid_destination_counts_and_cached_endpoint_reused`
  (fresh service per cap, slip `mock:a,missing:x,mock:a`,
  `ignore_invalid_endpoints(true)`: cap 2 rejects with zero resolver/producer
  calls; cap 3 succeeds with resolver calls `[mock:a, missing:x]` and producer
  calls `[mock:a, mock:a]`),
  `routing_slip_invalid_destination_stops_slip_without_later_dispatch`
  (fresh service, cold cache, `ignore_invalid_endpoints(false)`,
  `max_hops(3)`: `mock:a,missing:x,mock:b` fails with `ProcessorError`
  containing `Invalid endpoint`; resolver calls exactly `[mock:a, missing:x]`;
  producer calls exactly `[mock:a]`; `mock:b` neither resolved nor called),
  `routing_slip_producer_error_stops_slip_without_later_dispatch`
  (fresh service, cold cache, `max_hops(3)`: `mock:a,mock:fail,mock:b` where
  the `mock:fail` producer returns the sentinel
  `CamelError::ProcessorError("sentinel producer failure")`; the call fails
  with a `ProcessorError` whose message equals `sentinel producer failure`;
  resolver calls and producer calls are each exactly `[mock:a, mock:fail]`;
  `mock:b` neither resolved nor called),
  `routing_slip_custom_delimiter_counts_hops`,
  `routing_slip_zero_cap_rejects_one_hop`,
  `routing_slip_zero_cap_accepts_empty_slip`,
  plus the existing tests `routing_slip_cache_hit`,
  `routing_slip_invalid_endpoint_error`, and
  `routing_slip_ignore_invalid_endpoint` pass unchanged. Producer-error
  short-circuiting is proven only by
  `routing_slip_producer_error_stops_slip_without_later_dispatch`: the
  existing `routing_slip_target_error_fails_step` fails during slip
  expression evaluation, before any resolver or producer call.
- `camel-dsl/src/compile.rs` tests:
  `routing_slip_yaml_max_hops_defaults_and_overrides` (parse + compile),
  `routing_slip_yaml_route_max_hops_reaches_processor` (compiled YAML route
  in a real `CamelContext` with `max_hops: 4` and mock endpoints: the 5-URI
  slip `mock:a,mock:b,mock:c,mock:d,mock:e` fails naming cap 4 and count 5
  with no URI text and zero mock producer calls; the 4-URI slip
  `mock:a,mock:b,mock:c,mock:d` succeeds with mock producer call order
  `[mock:a, mock:b, mock:c, mock:d]`).
- `camel-builder/src/lib.rs`:
  `routing_slip_with_config_preserves_max_hops`.
- schema parity: `cargo xtask schema --check` exits 0 after regeneration.

## Affected crates

- camel-api: `RoutingSlipConfig::max_hops`, `DEFAULT_MAX_HOPS`.
- camel-processor: hop count check and fail-closed error.
- camel-dsl: AST/TSV/yaml/compile chain for `routing_slip.max_hops`.
- camel-builder: test coverage for builder config.
- camel-core: `DeclarativeRoutingSlip` variant + compiler arm + fixtures.
- camel-lint: regenerated embedded schema copy.

## Architecture boundaries

Runtime (camel-api config, camel-processor service) owns the cap decision; DSL
(camel-dsl) and compiler plumbing (camel-core) only carry the declared value.
No component or language crates change. The cap is enforced on the resolved
slip value, so a header-sourced slip cannot bypass the config ceiling.

## Alternatives considered

- Truncate like the recipient list: rejected; a routing slip that silently
  drops destinations changes route semantics and the order asks to fail closed.
- Validate `max_hops == 0` at construction: rejected as unnecessary scope;
  zero already fails closed at runtime and `RoutingSlipService::new` is
  infallible.
- New `eip-routing-slip` edit of `dsl/spec.md`: rejected; no owning capability
  exists and the eip-* naming is the project convention.
