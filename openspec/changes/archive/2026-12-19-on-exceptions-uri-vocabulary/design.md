# Design: on-exceptions-uri-vocabulary

## Audit — every raise site of `InvalidUri` and `EndpointUri`

### `CamelError::EndpointUri` (classified startup-unmatchable — confirmed)

- `camel-dsl/src/yaml.rs:1020` — duplicate-key fail-closed at YAML route
  parse (`combine_params`), load time.
- `camel-api/src/error.rs:787` — `From<EndpointUriError>` promotion
  (error.rs:391-395: fail-closed merge failures at endpoint build).
- `camel-builder/src/lib.rs:1088,1280` — URI merge failures at route
  assembly (startup).
- No other non-test raise sites (workspace grep). Zero in `camel-core/src`
  runtime code.

### `CamelError::InvalidUri` — full inventory, classified by window

Startup windows (URI/parameter text parsing at endpoint build, config
parse, or consumer creation):

- `camel-endpoint/src/uri.rs:64,71,81,111,118,129,161,170` — `parse_uri`
  internals.
- `camel-endpoint-macros/src/uri_config.rs` (generated, ~30 sites) — typed
  param parsing at endpoint configure/build.
- Component `from_uri`/`from_components`/`validate`/parse helpers and
  `create_endpoint`/`create_consumer` fail-fast rejections: seda
  (`lib.rs:219-392`), direct (`lib.rs:72-169`), file (`lib.rs:694-824`),
  http (`lib.rs:310+`, `static_config.rs:162-301`), exec
  (`endpoint.rs:115`, `lib.rs:64-83`), wasm (`lib.rs:79-141`; resolver
  called only from `create_endpoint`), keycloak (`from_uri`,
  `events_endpoint_config.rs`), llm (`endpoint.rs:32,76,175`,
  `lib.rs:226-305`; `resolve_provider` runs at producer creation),
  container, controlbus, log, mock, timer, validator, ws, mail,
  redis consumer (`consumer.rs`), rabbitmq (`config.rs`), redis config.
- LLM `create_consumer` rejection (docs/src/components/llm.md:298) — route
  startup.

Runtime windows (after route start, during exchange processing):

- **Redis producer-side `command=XREADGROUP` rejection — a confirmed
  live runtime raise path (audited built-in example).** The URI parses
  at startup (`config.rs:2144` test: `command=XREADGROUP&key=…` yields a
  valid `RedisEndpointConfig`), `create_producer` succeeds without
  command validation (`lib.rs:186-195`), and after connection checkout
  (`executor.rs:855-862` — checkout precedes dispatch, so route startup
  alone does not surface the rejection) the first exchange dispatch
  raises
  `Err(CamelError::InvalidUri("XREADGROUP is a consumer-only command"))`
  (`executor.rs:362-364`). The retry loop returns the failure unchanged
  (`executor.rs:996-998`) and the producer propagates it
  (`producer.rs:317-318`), so it reaches the route error handler, where
  `exception_kind_matches("InvalidUri", …)` matches today. This is not a
  closed set: the public `Processor` contract
  (`camel-api/src/processor.rs:11-22`) permits any producer to surface
  `CamelError` variants per exchange, so other runtime sources may
  exist; startup-only claims here are scoped to the audited built-in
  paths.
- Keycloak `build_path` per-exchange `InvalidUri`
  (`keycloak_producer.rs:49`, `admin_operation.rs:51-64`) is **re-wrapped
  to `ProcessorError`** at `keycloak_producer.rs:51-52` before
  propagation — not an `InvalidUri` surface.
- Dynamic EIPs (DynamicRouter/RoutingSlip/RecipientList): RESOLUTION
  failure is suppressed — the resolver `make_endpoint_resolver`
  (`camel-core/src/lifecycle/adapters/endpoint_resolver_factory.rs:32-62`)
  discards every resolution failure (parse error → `None` :38-41;
  endpoint/producer creation error → `None`; doc :26-27), and the
  endpoint pipeline turns that `None` into a `ProcessorError` raise or a
  recipient skip (`camel-processor/src/endpoint_pipeline.rs:73-84`;
  `dynamic_router.rs:94`, `routing_slip.rs:64`,
  `recipient_list.rs:176`). This suppression covers resolution only:
  errors raised by a SUCCESSFULLY resolved producer forward unchanged
  (`dynamic_router.rs:102`), so a producer's own runtime `InvalidUri`
  would still reach the route error handler — consistent with the kind
  staying matchable.

Corroborating classifications: `camel-cli` treats an `InvalidUri`
transport-failure cause as terminal ("never becomes valid on a later
attempt", `job/mod.rs:1908-1927`) and groups it into `is_harness_fault`
infrastructure faults (`test/expect_failure.rs:22-33`).

### Design-time probe (owner rule: probes run in design)

Probe (temporary test, since reverted; result recorded here): a scripted
RESP server (`BlockingPopServer` harness) + `FakeTopology` + real
`MultiplexedExecutor` + `RedisCommandExecutor::execute_command` with the
XREADGROUP fixture URI → **`Err(AttemptFailure { err:
CamelError::InvalidUri("XREADGROUP is a consumer-only command"), .. })`**
at exchange-processing time — connection checkout succeeded against the
fake server before dispatch (test passed 1/1). Provenance: the runtime
path was found by the spec-bless reviewer (`@experts/e_gpt` REJECT round
1), verified by code trace, then probe-confirmed.

### Vocabulary mechanics + canon state (unchanged from round 1)

Gate at `compile.rs:1334` (`supported_exception_kinds().contains`),
vocabulary `:1363-1385` (25 kinds incl. `InvalidUri` :1369), matcher arm
`:1448`, doc comment `:1344-1360`, guard test
`test_exception_kind_vocabulary_classification_guard` (~:3575) enforcing
no-pseudo-kinds + disjoint-union classification over
`ALL_CAMEL_ERROR_VARIANTS` {vocab, STARTUP_UNMATCHABLE_VARIANTS :3547,
DEFERRED_VARIANTS :3558, GROUPED_UNDER_KIND, TRANSPARENT_WRAPPER_VARIANTS},
grouped-target liveness. Pins: `:3463-3492` kind-list guard, `:4152+`
`sample_error_for_kind`, `:5007` matches-all, `:4232-4256` unmatchable
pins, `:4547+` startup/deferred-rejected loop.
Canon `dsl/spec.md:795` names `ConfigValidation`/`EndpointUri` as
startup-unmatchable; silent on `InvalidUri`. `error-handler/spec.md` has
no inventory. `docs/src/concepts/error-handling.md` lists no clause kinds.

## Decision (bd rc-j73x9)

**Keep `InvalidUri` in the vocabulary (matchable) and document the
asymmetry; `EndpointUri` stays startup-unmatchable.**

Rationale: `InvalidUri` has a probe-confirmed runtime raise path — the
Redis producer-side XREADGROUP rejection — so an
`on_exceptions kind: InvalidUri` clause is live and can fire today;
removing it (round-1 direction) would break working catch clauses and
contradict canon's requirement to include every variant raised during
data-plane execution. `EndpointUri` is construction/merge-time only and
never reaches a handler, so its unmatchable classification stands. The
asymmetry is deliberate and now gets recorded in code, canon, and docs.

## Approach

1. `camel-dsl/src/compile.rs`: extend the vocabulary doc comment
   (:1344-1360) with the `InvalidUri` runtime raise path (Redis
   XREADGROUP, citations) and the startup-family parse sites; extend the
   `STARTUP_UNMATCHABLE_VARIANTS` test comment (:3541-3546) to state that
   `InvalidUri` is deliberately excluded from that set because of the
   runtime path. No vocabulary/matcher/pin changes.
2. `camel-component-redis`: permanent test (blocking_pop_tests.rs
   harness) proving producer-side XREADGROUP dispatch returns
   `InvalidUri` at exchange-processing time — the probe, formalized.
3. Canon delta `specs/dsl/spec.md`: MODIFIED requirement
   `on_exceptions exception-kind vocabulary coverage` — add the
   `InvalidUri` clarification (runtime raise path + deliberate matchability)
   to the requirement body; all 8 existing scenario headers preserved;
   add one scenario
   `InvalidUri kind matches a producer-side command rejection`.
4. `docs/src/concepts/error-handling.md`: short "Unmatchable startup
   error kinds" note (EndpointUri/ConfigValidation unmatchable;
   InvalidUri matchable via the Redis producer rejection).

## Affected crates

- `camel-dsl`: doc comments only.
- `camel-component-redis`: one additive test.
- No `camel-api`, runtime, or component behaviour changes.

## Architecture boundaries

Documentation-and-test-only change. DSL keeps its vocabulary; components
keep their raise behaviour; CLI classifications already agree (the Redis
runtime rejection arrives after transport setup, outside the
`is_deterministic_transport_failure` window).

## Spec disposition

`skip_specs: false` — one MODIFIED requirement in `specs/dsl/spec.md`.
