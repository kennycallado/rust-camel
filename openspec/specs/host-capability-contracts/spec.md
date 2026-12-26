# host-capability-contracts Specification

## Purpose
TBD - created by archiving change host-capability-contracts. Update Purpose after archive.
## Requirements
### Requirement: Host capability vocabulary

The system SHALL provide, in `camel-api`, a `#[non_exhaustive]` enum
`HostCapability` naming what an execution host provides — `MonotonicClock`,
`WallClock`, `AsyncSleep`, `ParallelBranches`, `DetachedTasks`,
`BackgroundTasks`, `BlockingExecution`, `InstanceLocalState`, `SharedState`,
`DurableState`, `OutOfProcess`, `Transactions`, `DynamicDispatch` — with a
pinned `ALL` slice listing every variant in declaration order. The domain term
is *host capability*, always qualified; it is never shortened to "capability"
and never conflated with security capabilities (ADR-0034/0037/0050) or
component capabilities (ADR-0041).

#### Scenario: ALL is pinned to the declaration order

- **GIVEN** the `HostCapability` enum and its `ALL` slice
- **WHEN** a test enumerates `ALL`
- **THEN** every variant appears exactly once, in declaration order, and the
  count matches the variant list (an added variant breaks the test until `ALL`
  is updated)

#### Scenario: a newly added capability is not granted by default

- **GIVEN** a restricted host profile that provides no capabilities
- **WHEN** a variant is added to `HostCapability` later
- **THEN** the profile still provides nothing: a test iterating
  `HostCapability::ALL` shows no capability becomes available without an
  explicit `provides` call

### Requirement: Declared requirements versus unknown

The system SHALL provide `HostRequirements` with exactly two forms:
`Unknown` (the default — never classified) and `Declared(set)` (an explicit
claim; the set may be empty, which means "needs nothing"). Union SHALL absorb
to `Unknown` when either side is `Unknown`. A claim SHALL be bound to the
object it describes: replacing that object resets the claim to `Unknown`.

#### Scenario: unknown is not declared-empty

- **GIVEN** `HostRequirements::unknown()` and `HostRequirements::none()`
- **WHEN** they are compared
- **THEN** they differ; `unknown()` reports no capability set, `none()`
  reports an empty set

#### Scenario: union absorbs to unknown

- **GIVEN** requirements where one part is `Unknown` and another is
  `Declared` (even empty)
- **WHEN** they are combined with `union`
- **THEN** the result is `Unknown`: a part nobody understood makes the whole
  not understood

#### Scenario: a claim lapses when its object is replaced

- **GIVEN** a configuration whose claim was declared for the object it held
  (for example a splitter expression)
- **WHEN** that object is replaced with a different one
- **THEN** the requirement read from the configuration is `Unknown` again

### Requirement: Classified processor representation and the normative walk

The system SHALL provide `ClassifiedProcessor` in `camel-api`, pairing a
processor with its declared `HostRequirements`, as a sibling of
`OpaqueProcessor`; `OpaqueProcessor` SHALL keep its meaning (unknown).
`camel-core` SHALL add `BuilderStep::Classified(ClassifiedProcessor)` and the
walk over `BuilderStep` SHALL have no catch-all arm, so a new step variant
does not compile until it is classified. The walk SHALL visit nested steps
recursively and report locations naming the path (for example
`steps[1].split.steps[0].delay`). The step-to-need mapping below is normative
(the port of the prototype's walker; the checker reports every unmet need, not
only the first):

| Step | Needs |
|---|---|
| `Stop`, `Metric`, `DeclarativeRemoveHeader`, `Log` (literal message) | none |
| `Sampling` | `InstanceLocalState` (sampling window state) |
| `DeclarativeLog`, `DeclarativeThrow`, `DeclarativeSetHeader`, `DeclarativeSetHeaderIfAbsent`, `DeclarativeSetBody`, `DeclarativeSetProperty` | their message/value expression walked (literal values need nothing) |
| `DeclarativeFunction` | `OutOfProcess` (function invoker) |
| `Bean` | named extension (bean) lookup |
| `Script`, `DeclarativeScript`, `Validate`, `Sort` | their expression walked |
| `Processor` | unclassified |
| `Classified` | the processor's declared requirements (or unknown) |
| `LayeredTo` | unclassified layer factory + producer URI |
| `Layered` | unclassified layer factory + nested steps walked |
| `To` | producer URI (send) |
| `WireTap` | `DetachedTasks` (detached tap) + `AsyncSleep` (shutdown drain grace timeout) + producer URI (tap target) |
| `Enrich` | producer URI (resource, producer list); the strategy comes from the fixed built-in set and is engine-classified as needing nothing — an unknown strategy name keeps the existing configuration error and is not an unclassified extension; no step-level timer (the configured `timeout_ms` is not honored today, so no `AsyncSleep`) |
| `PollEnrich` | opens a polling consumer: the resource URI is a consumer need (consumer list); strategy rule as `Enrich`; the timeout, configured or the effective default, needs `AsyncSleep` |
| `DynamicRouter`, `DeclarativeDynamicRouter` | `DynamicDispatch` (runtime-chosen targets) + `MonotonicClock` (router bookkeeping); closure form unclassified; declarative expression walked |
| `RoutingSlip`, `DeclarativeRoutingSlip` | `DynamicDispatch`; closure form unclassified; declarative expression walked |
| `RecipientList`, `DeclarativeRecipientList` | `DynamicDispatch`; the target closure of the programmatic form is unclassified — independent of `DynamicDispatch`, granting the capability does not classify the closure; `parallel` → `ParallelBranches`; custom aggregation unclassified; declarative expression walked |
| `Delay` | `AsyncSleep` (delay) |
| `Throttle` | `MonotonicClock` (token refill) + `InstanceLocalState` (token bucket); delay strategy → `AsyncSleep`; nested steps walked |
| `LoadBalance` | non-random strategies → `InstanceLocalState`; nested steps walked |
| `Split`, `DeclarativeSplit` | splitter-expression claim (config form) or walked expression (declarative form); custom aggregation unclassified; `parallel` → `ParallelBranches`; nested steps walked |
| `StreamSplit`, `DeclarativeStreamSplit` | closure form unclassified; zip/tar/tar.gz format → `BlockingExecution` (archive decoding); custom aggregation unclassified; nested steps walked |
| `Multicast` | `parallel` → `ParallelBranches`; branch timeout → `AsyncSleep`; custom strategy unclassified; nested steps walked |
| `Aggregate` | `BackgroundTasks` (completion driver) + `MonotonicClock` (bucket age) + `SharedState` (buckets) + `AsyncSleep` (timeout task sleep / shutdown handoff timeout); correlation and completion expressions walked; closure forms unclassified |
| `Resequence` | `BackgroundTasks` (driver and gap timers) + `MonotonicClock` (InOut warning rate limit) + `SharedState` (ordering buffer) |
| `IdempotentConsumer` | `eager: true` → `MonotonicClock` (abandoned-token takeover deadlines); the bound named repository's declared requirements, resolved through the repository-carrier rule (`Unknown` when the name resolves to nothing); key expression walked; nested steps walked |
| `ClaimCheck` | `SharedState` (repository); key expression walked |
| `Cache` | `SharedState` (repository) + `WallClock` (entry expiry); key expression walked; `on_miss` steps walked |
| `CachePeekStale` | `SharedState` (repository) + `WallClock` (stale-while-revalidate expiry check); key expression walked |
| `CacheInvalidate`, `CacheClear`, `CacheStats` | `SharedState` (repository); expression keys walked |
| `Transacted` | `Transactions` (interactive transaction) + `MonotonicClock` (block/open deadline clock) + `AsyncSleep` (block/open deadline sleep); nested steps walked |
| `Filter`, `DeclarativeFilter` | predicate walked (declarative) or unclassified closure (programmatic); nested steps walked |
| `Choice`, `DeclarativeChoice` | when-predicates walked (declarative) or unclassified closures (programmatic); arm steps walked |
| `Loop`, `DeclarativeLoop` | while-predicate walked (declarative) or unclassified closure (programmatic); nested steps walked |
| `DoTry`, `DeclarativeDoTry` | try/catch/finally walked; catch matchers walked (declarative) or unclassified (programmatic) |

Route-level needs: the `from` URI is a consumer need; unit-of-work hook URIs
(`on_complete`, `on_failure`) are producer needs; a route error handler walks
its dead-letter URI (producer), retry backoff (`AsyncSleep`) and
`handled_by` URIs (producer); a circuit breaker needs `MonotonicClock`
(open/half-open windows) and `InstanceLocalState` (breaker state) and walks
its fallback; the presence of error-handler policies, `on_steps`, a fallback,
or a security policy/authenticator consults the route's extension declaration.

Language classification resolves the registered implementation, not the
spelling: a name that resolves to an engine-provided built-in language entry
is classified by the engine (`simple`, `jsonpath` and `xpath` pure, with
`simple`'s `date:` function adding `WallClock`; `rhai`, `js`, `javascript`
and `minijinja` needing `BlockingExecution`); a name that resolves to a
registered custom entry uses that entry's recorded declaration — a custom
implementation registered under a built-in spelling is not granted the
built-in's classification; a name that resolves to nothing is `Unknown`.
Data formats whose descriptors load through unclassified code — protobuf
marshal and unmarshal today — are `Unknown` in both directions, an explicit
exception to the classified-lowering rule.

#### Scenario: a classified step carries its declaration into the walk

- **GIVEN** a route step `BuilderStep::Classified(ClassifiedProcessor)`
  declared as needing a capability
- **WHEN** the walker collects the route's needs
- **THEN** the declared capability appears as a need and `Unknown` does not

#### Scenario: an unclassified processor is unknown

- **GIVEN** a route step holding `BuilderStep::Processor(OpaqueProcessor)`
- **WHEN** the walker collects the route's needs
- **THEN** the step yields `Unknown` requirements, whatever the processor does

#### Scenario: a new step variant cannot skip classification

- **GIVEN** the walker's match over `BuilderStep`
- **WHEN** a new `BuilderStep` variant is added without a walker arm
- **THEN** compilation fails (exhaustive by construction; no `_` arm exists)

#### Scenario: nested steps and language-bearing expressions are walked

- **GIVEN** a route whose split contains a delay step, and a log step whose
  message is an expression in a custom language
- **WHEN** the walker collects the route's needs against a restricted profile
  that provides neither need
- **THEN** one rejection reports the nested location for the delay's
  capability and a violation for the log's language-derived need

#### Scenario: a cache-peek-stale route without the wall clock is rejected

- **GIVEN** a restricted profile that provides every capability except
  `WallClock`, with `direct:` in its allowlisted consumer schemes, and a
  single-step route from `direct:` whose only step is a `cache_peek_stale` step
  bound to the built-in `memory` cache repository with a built-in Simple
  literal key
- **WHEN** the route is admitted through `CamelContext::add_route_definition`
- **THEN** admission fails with `CamelError::HostCapability` whose violation
  names the `WallClock` capability at the cache step's location, because the
  processor reads the wall clock to compute the stale flag

#### Scenario: a cache-peek-stale route with the wall clock is admitted

- **GIVEN** a restricted profile that provides `SharedState` and `WallClock`,
  with `direct:` in its allowlisted consumer schemes, and a single-step route
  from `direct:` whose only step is a `cache_peek_stale` step bound to the
  built-in `memory` cache repository with a built-in Simple literal key
- **WHEN** the route is admitted through `CamelContext::add_route_definition`
- **THEN** host admission passes: the step claims exactly `SharedState` +
  `WallClock`, so a profile without `MonotonicClock` still admits it

#### Scenario: a resequence route without the monotonic clock is rejected

- **GIVEN** a restricted profile that provides every capability except
  `MonotonicClock`, with `direct:` in its allowlisted consumer schemes, and a
  single-step route from `direct:` whose only step is a `resequence` step
- **WHEN** the route is admitted through `CamelContext::add_route_definition`
- **THEN** admission fails with `CamelError::HostCapability` whose violation
  names the `MonotonicClock` capability at the resequence step's location,
  because the resequencer reads the monotonic clock for the InOut warning rate
  limit

#### Scenario: a resequence route with the monotonic clock is admitted

- **GIVEN** a restricted profile that provides `BackgroundTasks`,
  `SharedState` and `MonotonicClock`, with `direct:` in its allowlisted
  consumer schemes, and a single-step route from `direct:` whose only step is a
  `resequence` step
- **WHEN** the route is admitted through `CamelContext::add_route_definition`
- **THEN** host admission passes: the step claims exactly `BackgroundTasks` +
  `MonotonicClock` + `SharedState`, so a profile without `WallClock` still
  admits it

#### Scenario: a transacted route without the monotonic clock is rejected

- **GIVEN** a restricted profile that provides every capability except
  `MonotonicClock`, with `direct:` in its allowlisted consumer schemes, a
  `pg` transaction manager registered (a walk-seam manager that never opens a
  session), and a PostgreSQL URL catalog installed, and a single-step route
  from `direct:` whose only step is a `transacted` block with no nested steps
- **WHEN** the route is admitted through `CamelContext::add_route_definition`
- **THEN** admission fails with `CamelError::HostCapability` whose violation
  names the `MonotonicClock` capability at the transacted step's location,
  because the block runner reads the monotonic clock at block entry and to
  adjudicate open deadlines

#### Scenario: a transacted route with the exact declared set is admitted

- **GIVEN** a restricted profile that provides `Transactions`,
  `MonotonicClock` and `AsyncSleep`, with `direct:` in its allowlisted
  consumer schemes, a `pg` transaction manager registered (a walk-seam
  manager that never opens a session), and a PostgreSQL URL catalog installed,
  and a single-step route from `direct:` whose only step is
  a `transacted` block with no nested steps
- **WHEN** the route is admitted through `CamelContext::add_route_definition`
- **THEN** host admission passes: the block claims exactly `Transactions` +
  `MonotonicClock` + `AsyncSleep`, so a profile without `WallClock` or
  `BackgroundTasks` still admits it

#### Scenario: a transacted route without async sleep is rejected

- **GIVEN** a restricted profile that provides every capability except
  `AsyncSleep`, with `direct:` in its allowlisted consumer schemes, a
  `pg` transaction manager registered (a walk-seam manager that never opens a
  session), and a PostgreSQL URL catalog installed, and a single-step route
  from `direct:` whose only step is a `transacted` block with no nested steps
- **WHEN** the route is admitted through `CamelContext::add_route_definition`
- **THEN** admission fails with `CamelError::HostCapability` whose violation
  names the `AsyncSleep` capability at the transacted step's location,
  because the block runner awaits the block deadline for the open race and
  the body deadline

#### Scenario: an aggregate route without async sleep is rejected

- **GIVEN** a restricted profile that provides every capability except
  `AsyncSleep`, with `direct:` in its allowlisted consumer schemes, and a
  single-step route from `direct:` whose only step is an `aggregate` step
  correlated by direct lookup of the `orderId` header and
  completed at size 1 (no custom expressions or closures)
- **WHEN** the route is admitted through `CamelContext::add_route_definition`
- **THEN** admission fails with `CamelError::HostCapability` whose violation
  names the `AsyncSleep` capability at the aggregate step's location, because
  the aggregator sleeps for completion timeouts and bounds shutdown handoff
  with a deadline

#### Scenario: an aggregate route with the exact declared set is admitted

- **GIVEN** a restricted profile that provides `BackgroundTasks`,
  `MonotonicClock`, `SharedState` and `AsyncSleep`, with `direct:` in its
  allowlisted consumer schemes, and a single-step route from `direct:` whose
  only step is an `aggregate` step correlated by direct lookup of the
  `orderId` header and completed at size 1 (no custom expressions or
  closures)
- **WHEN** the route is admitted through `CamelContext::add_route_definition`
- **THEN** host admission passes: the step claims exactly `BackgroundTasks` +
  `MonotonicClock` + `SharedState` + `AsyncSleep`, so a profile without
  `WallClock` still admits it

#### Scenario: a wire tap route without async sleep is rejected

- **GIVEN** a restricted profile that provides every capability except
  `AsyncSleep`, with `direct:` in its allowlisted consumer schemes,
  `mock:` in its allowlisted producer schemes and the built-in mock producer
  registered, and a single-step route from
  `direct:` whose only step is a `wire_tap` step targeting `mock:tap`
- **WHEN** the route is admitted through `CamelContext::add_route_definition`
- **THEN** admission fails with `CamelError::HostCapability` whose violation
  names the `AsyncSleep` capability at the wire tap step's location, because
  shutdown drains in-flight taps within a bounded grace period

#### Scenario: a wire tap route with the exact declared set is admitted

- **GIVEN** a restricted profile that provides `DetachedTasks` and
  `AsyncSleep`, with `direct:` in its allowlisted consumer schemes,
  `mock:` in its allowlisted producer schemes and the built-in mock producer
  registered, and a single-step route from
  `direct:` whose only step is a `wire_tap` step targeting `mock:tap`
- **WHEN** the route is admitted through `CamelContext::add_route_definition`
- **THEN** host admission passes: the step claims exactly `DetachedTasks` +
  `AsyncSleep` plus the tap-target producer URI, so a profile without
  `WallClock` still admits it

### Requirement: Host profiles

The system SHALL provide `HostProfile` in `camel-core` with two kinds.
`native()` is the open-world default: it accepts unclassified code, leaves
endpoint schemes to the registry, has every capability available, and passes
host admission for every route — its admission cannot be restricted, and it
exposes no restricting mutators. `restricted(name)` is an allowlist built
through restricting mutators only: it starts providing no capability, with
both scheme lists empty (no consumer and no producer scheme allowed until the
host lists them, separately); `provides` adds capabilities, `without` removes
one with whose-limit-it-is and a reason, `accepting_instance_state` adds
exactly `InstanceLocalState`, and `accepting_unclassified` accepts unclassified
code (it waives only unknown requirements, never a known unmet need). The
profile holds no name-keyed classifications — a name is not an object; named
extensions resolve through the checker's registry lookup at admission time.
A host that accepts unclassified code takes responsibility for it.
Declarations are trusted, unchecked compatibility claims — as trustworthy as
the code that made them — never a security boundary; untrusted code is
contained by the mechanisms of ADR-0050.

#### Scenario: a native profile passes host admission for every route

- **GIVEN** `HostProfile::native()`
- **WHEN** any route — classified, unclassified, or needing any capability in
  `HostCapability::ALL` — is validated
- **THEN** host admission passes: no host-capability violation is reported
  (failures unrelated to host admission, such as a duplicate route id, keep
  their existing errors)

#### Scenario: restricted rejects what it does not provide

- **GIVEN** a restricted profile that provides no capabilities
- **WHEN** a route needs `AsyncSleep` or holds unclassified code
- **THEN** validation reports a violation for the capability and rejects the
  unclassified step

#### Scenario: consumer and producer scheme allowlists are separate and start empty

- **GIVEN** a restricted profile whose consumer scheme list contains `http`,
  whose producer list is empty, and that provides no `AsyncSleep`
- **WHEN** a route consumes from `http://...`, produces to `http://...`, and
  poll-enriches a resource at `http://...` (a polling consumer) with no
  timeout configured, while a second route enriches a resource at
  `http://...` (a producer call), also with no timeout configured
- **THEN** the route consumer endpoint and the poll-enrich resource are
  allowed, the producer endpoint and the enrich resource are rejected; the
  poll-enrich route is also rejected for `AsyncSleep` at the poll step (its
  effective default timeout) while the plain enrich route — whose configured
  timeout is not honored today — reports no timer need; with both scheme
  lists unconfigured, no endpoint is allowed

#### Scenario: accepting unclassified code is explicit and bounded

- **GIVEN** a restricted profile configured to accept unclassified code, and a
  route that both holds a processor nobody classified and needs `AsyncSleep`
- **WHEN** the route is validated against a profile that does not provide
  `AsyncSleep`
- **THEN** the unclassified step no longer produces a violation, but the route
  is still rejected for the known unmet capability

### Requirement: Typed load-time rejection

The system SHALL reject a route a profile cannot run with
`CamelError::HostCapability`, classified `host_capability`, carrying every
violation with route id, location, missing requirement, whose limit it is
(`Unavailability`), what the requirement is needed for, and the profile's
reason. Violation text names the *host capability* and the header names the
*host profile*. The error SHALL stay typed everywhere it crosses: the
registration port SHALL carry it as a typed `CamelError` (mirroring the
transaction-error precedent, never flattened to text), and the domain layer
SHALL carry it as a typed `DomainError::HostCapability`. One rejection SHALL
report all violations found — including violations inherited from a handler
the route relies on — each with its own location.

#### Scenario: violations are located and typed

- **GIVEN** a restricted profile without `InstanceLocalState`
- **WHEN** a route using a step that needs it is validated
- **THEN** the error is `CamelError::HostCapability`, its violation names the
  route, the step location, the missing capability, whose limit it is, and the
  profile's reason, and `classify` reports `host_capability`

#### Scenario: the error crosses registration typed

- **GIVEN** a route that a restricted profile must reject
- **WHEN** it is submitted through the registration port
- **THEN** the caller can match on the typed host-capability error (including
  its violations) without parsing formatted text

#### Scenario: one rejection reports local and inherited violations

- **GIVEN** a route that needs an unprovided capability and, lacking a handler
  of its own, relies on a global error handler whose declaration also needs an
  unprovided capability
- **WHEN** the route is validated
- **THEN** one `HostCapabilityError` carries both violations with distinct
  locations; a route with its own handler is checked against its own handler
  instead

### Requirement: Extension-point classification rule

The system SHALL give every extension point a declaration carrier, per this
normative table:

| Extension point | Carrier |
|---|---|
| Pre-built processors, closures, predicates, expressions (programmatic forms) | a classified declaration by the code that built them; otherwise unknown |
| Built-in DSL/builder lowerings built from literals | classified at construction (data formats that load descriptors through unclassified code — protobuf today — stay unknown) |
| Splitter expressions | the splitter configuration's bound claim; lapses when the expression is replaced |
| Error-handler matchers, `on_steps` pipelines, circuit-breaker fallbacks, security policies and authenticators | the route definition's extension declaration; replacing the handler, a fallback-carrying breaker, or a security setting resets it |
| Beans, custom languages | the registry entry: an additive classified registration records the declaration together with the object; registering without one records `Unknown`; an unregistered name resolves to `Unknown`; the profile holds no name-keyed table |
| Named idempotent repositories | the registry entry (the repository object plus its `HostRequirements`): the plain `register_idempotent_repository` records `Unknown`; an additive `register_idempotent_repository_classified` records the declaration together with the object; the context builder's default `memory` registration and camel-config's `redb`/`redis` registrations use the classified form; an unregistered name resolves to `Unknown`; the profile holds no name-keyed table |
| Built-in languages and named enrichment strategies (a fixed engine set) | the engine, per the language table in the walk requirement |
| Layers (`LayerFactory`) and anonymous custom strategies | no carrier — always unknown |
| Registry-resolved security policies (`ref`, `wasm`, `permission`) | unknown unless their host declaration says otherwise |
| The global error handler | a host-side declaration installed with it; consulted only for routes that rely on it; replacing the handler resets the declaration |

Code the walk cannot see into is `Unknown` unless declared otherwise.

#### Scenario: unclassified closure is rejected unless vouched

- **GIVEN** a restricted profile and a route whose step is a user closure
- **WHEN** nobody vouches for it
- **THEN** the route is rejected as unclassified; when the author vouches via
  a classified declaration, the route is accepted

#### Scenario: the declaration follows the registry entry, not the name

- **GIVEN** the same `HostProfile` value installed on two contexts; context 1
  registered bean `foo` through a classified registration declaring it needs
  nothing, context 2 registered a different implementation under the same
  name without a declaration (registries accept no in-place replacement — a
  new registry is a new host)
- **WHEN** a route referencing `bean:foo` is validated in each context
- **THEN** it passes host admission in context 1 and is rejected as
  unclassified in context 2 — the declaration lives in the registry entry
  with the object, so a shared profile cannot carry a stale name-keyed claim

#### Scenario: built-in and custom languages classify differently

- **GIVEN** a route whose expression uses an engine-provided built-in
  language, and another whose expression uses a custom implementation
  registered under a built-in spelling (the built-in feature disabled), and a
  third using a name with no registry entry
- **WHEN** validated against a restricted profile
- **THEN** the engine-provided built-in is classified by the engine, the
  custom entry uses its own recorded declaration (the spelling grants
  nothing), and the unregistered name is `Unknown` and rejected

#### Scenario: the global error handler carrier is consulted only when relied upon

- **GIVEN** a host-declared global error handler with unclassified matchers
- **WHEN** a route with its own handler is validated
- **THEN** the global declaration is not consulted; a route without its own
  handler is validated against the host's declaration

#### Scenario: a named repository's declaration follows its registry entry

- **GIVEN** two contexts under the same restricted profile that provides
  `SharedState` and `MonotonicClock`; context 1 registered an idempotent
  repository under the name `store` through the classified form declaring
  exactly what it reads, context 2 registered a different implementation
  under the same name through the plain form (registries accept no
  in-place replacement — a new registry is a new host)
- **WHEN** an idempotent route binding `store` by name is validated in each
  context
- **THEN** it passes host admission in context 1 and is rejected as
  unclassified in context 2 — the plain registration records `Unknown`, so
  neither the name nor the spelling grants a claim

#### Scenario: a failed duplicate registration preserves object and declaration

- **GIVEN** a context whose `store` idempotent repository was registered
  through the classified form with a declared requirement set
- **WHEN** a second registration under the same name is attempted (classified
  or plain)
- **THEN** the registration fails with the existing already-registered error,
  and the route walk afterwards still consults the ORIGINAL object and its
  original declaration — a duplicate attempt can never replace the object or
  rewrite its claim

### Requirement: State capabilities are distinct

The system SHALL treat instance-local, shared, and durable state as three
separate `HostCapability` variants. Accepting one SHALL never provide another.

#### Scenario: instance-local acceptance does not enable shared or durable state

- **GIVEN** a restricted profile that provides exactly `InstanceLocalState`
- **WHEN** a route needs `SharedState` or `DurableState`
- **THEN** the route is rejected; only a profile that explicitly provides the
  needed state capability admits it

### Requirement: Target-neutral clock seam

The system SHALL provide, in `camel-api`, a `clock` module that exposes the monotonic
clock, the wall clock, sleeping, and deadline timeouts on every workspace target, with
free functions `now() -> clock::Instant` (monotonic), `wall_now() -> clock::SystemTime`
(wall clock), `sleep(Duration)` (awaitable timer), and
`timeout<F: Future>(Duration, F) -> Result<F::Output, Elapsed>` (awaitable deadline), plus
`Instant`, `SystemTime`, `UNIX_EPOCH`, and `Elapsed` re-exported from the module. On
native and WASI targets (`cfg(not(all(target_arch = "wasm32", target_os = "unknown")))`)
the clock types and the timer items SHALL be `std`/`tokio::time` re-exports — `sleep`,
`timeout`, and `Elapsed` are Tokio's own items, not new wrappers — with `now`/`wall_now`
as one-line wrappers over `std`. On the JavaScript target
(`cfg(all(target_arch = "wasm32", target_os = "unknown"))`) the module SHALL substitute
`web-time` clocks and a `gloo-timers` timer implementation behind the same awaited outputs
(native `timeout` accepts `IntoFuture` and returns Tokio's `Timeout`; the JavaScript
`timeout` accepts a `Future` and returns an opaque future).
The crate root SHALL re-export `clock`, `Elapsed`, `now`, `sleep`, `timeout`, and
`wall_now`. The module SHALL NOT introduce a `Clock` trait.

#### Scenario: Native passthrough is behaviour-identical

- **GIVEN** a native (or `wasm32-wasip1`/`wasm32-wasip2`) build of `camel-api`
- **WHEN** a caller invokes `clock::sleep`, `clock::timeout`, `clock::now`, or `clock::wall_now`
- **THEN** the timer calls resolve to `tokio::time`/`std` re-exports with unchanged
  behaviour, and existing delay, throttle, circuit-breaker, dynamic-router, and Simple
  `date:` behaviour is untouched because those sites still call the platform APIs directly

#### Scenario: Crate root re-exports resolve

- **GIVEN** the `camel-api` crate root
- **WHEN** a downstream caller names `camel_api::{clock, Elapsed, now, sleep, timeout, wall_now}`
- **THEN** all items resolve, while `Instant`/`SystemTime`/`UNIX_EPOCH` remain qualified
  under `clock::`

#### Scenario: WASI build pulls none of the JS crates

- **GIVEN** a `wasm32-wasip2` build of `camel-api`
- **WHEN** the dependency graph is resolved
- **THEN** neither `web-time` nor `gloo-timers` nor `wasm-bindgen-futures` appears among
  camel-api's dependencies for that target, because all three are declared only in the
  `target_os = "unknown"` cfg manifest section

#### Scenario: Native builds are unaffected

- **GIVEN** a native build of `camel-api`
- **WHEN** the dependency graph is resolved and the existing suites run
- **THEN** the JS backend crates are absent, and no existing native test or build changes
  behaviour

#### Scenario: Zero-duration sleep completes immediately

- **GIVEN** a caller awaiting `clock::sleep(Duration::ZERO)`
- **WHEN** the await runs
- **THEN** it completes without waiting, matching Tokio's zero-duration behaviour on
  native and the early-return path on the JavaScript backend

#### Scenario: Sub-millisecond remainder rounds up

- **GIVEN** a JavaScript-backend sleep of a duration with a sub-millisecond remainder
- **WHEN** the chunk computation runs
- **THEN** the final chunk is rounded up to the next whole millisecond (400 µs sleeps
  1 ms; 2.3 ms sleeps 3 ms), never truncating to an immediate return

#### Scenario: Extreme durations split into timer-sized chunks

- **GIVEN** a JavaScript-backend sleep longer than `i32::MAX` milliseconds
- **WHEN** the chunk computation runs
- **THEN** the duration splits, in order, into chunks each at most `i32::MAX` ms whose sum
  equals the request rounded up to the next whole millisecond (for example
  `i32::MAX` ms + 400 µs yields `[i32::MAX ms, 1 ms]`), and `Duration::MAX` yields a
  bounded prefix of such chunks without materialising an unbounded list

#### Scenario: Timeout prefers the future when both are ready

- **GIVEN** `clock::timeout` whose future input starts pending and whose timer registers
  while the input is pending (one poll to `Pending` under Tokio paused time)
- **WHEN** the input becomes ready and the clock advances past the deadline, so both the
  future and the deadline are ready at the decisive poll
- **THEN** the timeout returns `Ok` with the future's output — with both sides ready the
  winner reveals the poll order, distinguishing future-first polling from a deadline-first
  regression; a plain zero-deadline await of an already-ready future is Tokio passthrough
  behaviour and documents the zero-deadline contract but does not by itself prove the
  poll order

#### Scenario: Dropped pending timer delivers no expiry signal

- **GIVEN** two identical sleep-and-signal futures under Tokio paused time — an undropped
  positive control, and a negative control held in a `Box::pin`, polled once to `Pending`,
  then dropped before its deadline (dropping a `tokio::pin!` wrapper does not drop the
  future, so the negative control must be boxed for the drop to be real)
- **WHEN** the clock advances past the deadline
- **THEN** the positive control delivers its value to its receiver, so the harness
  demonstrably observes timer expiry, while the dropped control's receiver yields no value
  (its channel closes without a send); the JavaScript backend's actual `clearTimeout`
  cancellation stays UNVERIFIED without a JS host

#### Scenario: Frozen-clock caveat is documented

- **GIVEN** the `camel_api::clock` rustdoc
- **WHEN** a reader checks the documented contract
- **THEN** the doc states that a monotonic clock may not advance during CPU-only execution
  on every host, that sleep is timer-based rather than clock-arithmetic-based for that
  reason, the resolution limits that follow, and which JavaScript-host behaviours remain
  UNVERIFIED without a JS host (`setTimeout` firing, drop-to-`clearTimeout` cancellation,
  zero-duration/timeout parity, `performance.now` monotonicity)

### Requirement: Production execution paths read time through the clock seam

In `camel-processor` and `camel-language-simple`, production route-execution-path code
SHALL obtain the four covered time operations — reading the monotonic clock, reading the
wall clock, awaiting a timer, and awaiting a deadline timeout — through the `camel-api`
clock module's free functions (`now`, `wall_now`, `sleep`, `timeout`), rather than calling
`std::time::{Instant, SystemTime}` constructors, `tokio::time::sleep`, or
`tokio::time::timeout` directly, or reading the monotonic clock implicitly via
`Instant::elapsed`. Test code SHALL be exempt: a test's own clock reads, injected clocks,
and sleeps assert on real or virtual time and are not production time use. The landed
"Target-neutral clock seam" requirement's statement that these sites call the platform
APIs directly describes the pre-adoption baseline; its native/WASI passthrough parity
guarantee still applies unchanged after adoption. Exactly one production site is exempt
from this requirement: the cache staleness comparison against `CacheEntry::expires_at` in
`camel-processor` (the entry's expiry is stored as the platform `SystemTime` type, so a
seam comparison would not type-check on the JavaScript target); every other site in the
two crates, including all private clock fields this change migrates, SHALL move to the
seam.

#### Scenario: EIP processor timing resolves through the seam

- **GIVEN** the delay, throttle, circuit-breaker (including its open-duration expiry
  check), resequencer, aggregator, error-handler redelivery backoff, multicast branch
  timeout, wire-tap drain grace, dynamic-router iteration budget, and idempotent-consumer
  abandoned-token clock binding in `camel-processor`, and the Simple `${date:...}`
  wall-clock expressions of `camel-language-simple`
- **WHEN** their production code reads a clock, awaits a timer or deadline timeout, or
  binds a clock function into an internal registry
- **THEN** the call resolves through a `camel_api::clock` free function, and behaviour on
  native targets is unchanged because the seam re-exports the same `std`/`tokio` items
  there, while the landed requirement's direct-call rationale is understood as the
  pre-adoption baseline

#### Scenario: Gated EIPs are testable without wall-clock sleeps

- **GIVEN** a tokio test with paused time (`start_paused = true`) that exercises a
  timing-dependent EIP (delay or throttle) through its public processor API
- **WHEN** the gated call is first polled with an exhausted delay or token budget
- **THEN** the poll returns `Pending` with the timer armed, and awaiting the same future
  under the runtime's auto-advance (for the delay EIP) or after a deterministic refill
  injection into the fixture (for the throttle EIP) completes the call with the measured
  virtual elapsed time at least the configured delay or the recorded timer wait, proving
  the path is gated by its timer rather than by wall-clock time; which calls go through
  the seam is established by the source audit, not by this runtime test

### Requirement: Host-selected branch execution mode

The system SHALL provide, in `camel-api`, a `#[non_exhaustive]` enum
`branch_concurrency::BranchConcurrency` with variants `Tasks` (the `Default`)
and `Cooperative`, carried to the parallel EIPs (`split`, `multicast`,
`recipient_list`) as a task-local read at branch-set construction, selected
once by the host through an independent setting on the execution controller
builder. The mode SHALL NOT be inferred from the presence of an ambient Tokio
runtime: a runtime being present does not decide how branches run. `camel-processor`
SHALL route the branches of all three parallel EIPs through one branch-set
abstraction: under `Tasks` each branch is a spawned Tokio task (`JoinSet`);
under `Cooperative` all branches are polled together from the calling task
(`FuturesUnordered`) and no CPU parallelism is provided — during the poll of a
branch that does not yield, no sibling branch is polled, while async
concurrency (sibling polls interleaved at yield points) is preserved.
Under `Tasks` with no ambient runtime the EIP SHALL return a typed
`CamelError` naming `BranchConcurrency::Tasks` instead of panicking; under
`Cooperative` the branches SHALL run with no runtime present and SHALL NOT
degrade to sequential execution. In both modes the per-EIP contracts are
unchanged from the native baseline: split and multicast aggregates follow
branch index while recipient-list results follow completion order;
`parallel_limit` bounds concurrency without reducing it below demand; a
panicking branch is contained and reported as a failed branch with its index
(or, for recipient list, as a failed recipient participating in the
`stop_on_exception` accounting); dropping the run future cancels the branches.
Early termination is per EIP: for split and multicast, after a branch reports
`Stop`, branches that have not started are skipped and running ones finish,
with the lowest branch index winning, and a failed branch does not close that
gate; for recipient list, with `stop_on_exception` enabled the first failure
observed (error or contained panic) returns at once and the remaining
recipients are cancelled. Cooperative branch disposal and completion SHALL be
panic-safe: cancelling or dropping pending cooperative branches (fail-fast
abort or drop of the run future) SHALL NOT let a panic from a pending
branch's destructor escape the EIP or replace the primary failure, a panic
unwinding out of a cooperative branch's poll (for example a destructor
running when the future's state is destroyed on completion) SHALL be caught
at the branch-set boundary and surfaced through the same branch-failure shape
the `Tasks` arm produces, and a caught panic payload SHALL NOT be given a
second chance to unwind (its drop is not re-thrown); `Tasks`' native mapping
is preserved. The task-local inheritance
difference is a documented contract: spawned branches (Tasks) do NOT inherit
`CANCEL_TOKEN`, `DISPATCH_CANCEL`, `BLOCK_SESSION`, or the direct-call inline
guard, while cooperative branches (Cooperative) polled on the calling task DO
inherit them. Inherited cancellation state is real: cancellation checks that
are skipped in spawned branches run in cooperative ones, and cooperative
visibility of `BLOCK_SESSION` cannot enable an invalid join because a SQL step
joins a transacted block only through its own baked join-scope id (ADR-0101):
a branch SQL step whose baked scope id differs from the visible block
session's scope fails with the scope-mismatch error and never joins, and a
branch SQL step with no baked join scope never joins. The direct-call inline
guard SHALL inherit ancestor hops, not sibling mutations: a cooperative branch
sees the dispatch hops of its ancestors (re-entering an endpoint on its own
ancestor chain is still a cycle error) but not the concurrent hops of sibling
branches (overlapping siblings calling the same endpoint succeed). Guard
bookkeeping is per chain: each fork assigns its children distinct identities,
the nesting-depth limit counts active ancestor-and-own-chain hops (not
siblings'), and a guard removes only the hop identity it stored when it
entered — never a hop derived from the ambient lineage at drop — so dropping
one sibling's guard cannot erase another sibling's cycle protection. The
ADR-0101 lexical load
rejections are unchanged: there is no blanket prohibition of parallel EIPs
inside transacted blocks, and a parallel EIP in a block that reaches no joined
SQL step remains legal in both modes.

#### Scenario: The host selects the mode explicitly

- **GIVEN** an execution controller built with `BranchConcurrency::Cooperative`
- **WHEN** a parallel split runs inside a Tokio runtime
- **THEN** the branches are still polled cooperatively on the calling task
  (the ambient runtime does not override the host's selection)

#### Scenario: Tasks without a runtime is a typed error

- **GIVEN** the host selection is `Tasks` (or unset) and no Tokio runtime is
  ambient
- **WHEN** a parallel EIP constructs its branch set
- **THEN** the EIP fails with a typed `CamelError` whose message names
  `BranchConcurrency::Tasks`, and no panic escapes

#### Scenario: Cooperative is never silently sequential

- **GIVEN** the host selection is `Cooperative` and `N` branches synchronize
  on a rendezvous that releases only when all `N` have started, with
  `parallel_limit` admitting all participants and a bounded give-up so a
  sequential execution fails the rendezvous instead of deadlocking
- **WHEN** the parallel EIP runs the branches with no runtime present
- **THEN** all `N` branches are in flight concurrently (the rendezvous
  releases and peak in-flight equals `N`); the same branches run sequentially
  fail the rendezvous

#### Scenario: Cooperative polls no sibling during a non-yielding poll

- **GIVEN** the host selection is `Cooperative` and one branch performs work
  without yielding
- **WHEN** the parallel EIP runs three branches
- **THEN** no sibling branch is polled during the non-yielding branch's poll
  (sibling polls may happen before and after it) — async concurrency only, no
  CPU parallelism

#### Scenario: Task-local inheritance difference is asserted

- **GIVEN** a task-local marker (standing in for `CANCEL_TOKEN`,
  `DISPATCH_CANCEL`, `BLOCK_SESSION`, or the inline guard) installed around
  the parallel EIP
- **WHEN** each branch reads the marker in `Tasks` mode and in `Cooperative`
  mode
- **THEN** spawned branches observe the marker absent and cooperative branches
  observe it present

#### Scenario: Cooperative sibling disposal cannot launder or replace the primary failure

- **GIVEN** a cooperative host, a recipient list with `stop_on_exception`
  whose branches include one that fails and pending branches whose
  destructors panic when dropped
- **WHEN** the fail-fast abort cancels the pending branches
- **THEN** no destructor panic escapes the EIP and the recipient list returns
  the original branch failure, unchanged from the `Tasks` mapping
- **GIVEN** the same shape with no fail-fast (a split, which reports failures
  only after all branches finish, and a recipient list without
  `stop_on_exception`)
- **WHEN** the EIP's run future is dropped mid-flight with pending branches
  whose destructors panic
- **THEN** no destructor panic escapes the drop (and no result is produced)

#### Scenario: Overlapping cooperative siblings calling the same endpoint succeed

- **GIVEN** a cooperative host and two sibling branches, neither descended
  from a chain that called the endpoint, whose routes reach the same
  `direct:` endpoint and suspend inside it
- **WHEN** the siblings run concurrently on the calling task
- **THEN** both calls succeed (the first sibling's active hop does not reject
  the second), and dropping one sibling's guard leaves the other's cycle
  protection intact

#### Scenario: Re-entering an endpoint on a branch's own ancestor chain is still a cycle

- **GIVEN** a cooperative host and a branch reached from a chain that itself
  called `direct:X` (an active ancestor hop)
- **WHEN** the branch re-enters `direct:X`
- **THEN** the call is rejected with the cycle error, and the guard's nesting
  depth limit counts ancestor and own-chain hops while ignoring sibling
  branches' hops (65 concurrent sibling hops are not a depth error)

#### Scenario: Cooperative visibility of BLOCK_SESSION cannot enable an invalid join

- **GIVEN** a transacted block session installed as `BLOCK_SESSION` and a
  parallel branch executing a SQL step on the SAME datasource inside the
  block, exercised at the runtime join layer
- **WHEN** the step is `Managed` with a baked join scope id that differs from
  the block session's scope id
- **THEN** under `Cooperative` (session visible) the step fails with
  `JoinScopeMismatch`, and under `Tasks` (session absent in the spawned
  branch) it fails with the fail-closed `JoinSessionMissing` admission error;
  in neither case does it join
- **WHEN** the step is `Managed` with no baked join scope
- **THEN** it is rejected with `ManagedOutsideBlock` in BOTH modes
- **WHEN** the step is `Auto` (no baked join scope)
- **THEN** it executes autonomously in both modes and never joins the block's
  transaction

#### Scenario: Parallel EIP inside a transacted block that joins no SQL step stays legal

- **GIVEN** a route whose transacted block contains a parallel split that
  reaches no joined SQL step
- **WHEN** the route is loaded under a cooperative host
- **THEN** the load succeeds with the same typed outcome as under a Tasks
  host, and every construct ADR-0101 rejects today is rejected with the same
  typed error as under a Tasks host

### Requirement: Branch mode installed at every pipeline entry

The system SHALL install the host-selected branch mode explicitly at every
pipeline entry and continuation — the route pipeline at registration, the
compiled route pipeline (explicit compilation, hot-reload swap, dry-run), the
aggregate-split pre and post pipelines, and the resequencer post-continuation —
by wrapping each compiled pipeline with a scope that re-installs the host
mode, INCLUDING the default mode, so that a default-mode pipeline never
inherits an incompatible mode from an enclosing execution context (for
example a default pipeline entered inline from inside a cooperative scope).
The installed mode SHALL be observable at run time by the parallel EIPs, and
each propagation site SHALL be pinned by a test that fails when that site's
wrapper is removed: registration, compilation, hot-reload swap, dry-run
pipeline, aggregate-split pre pipeline, aggregate-split post pipeline, and
resequencer continuation. Nested parallel EIPs (a split inside a multicast
branch) carry no wrapper of their own and SHALL be pinned by a separate test
asserting the nested EIP observes the enclosing host mode in both selections.
Detached tasks (wire-tap tap tasks, aggregator maintenance and timeout tasks,
resequencer driver and timer tasks, seda forwarders) SHALL remain unscoped:
they are not pipeline entries, and detached execution is a separate host
capability out of scope for this requirement. The default mode adds a
per-pipeline wrapper; the wrapper's overhead SHALL be measured on the same
host by running the same `pipeline_throughput` workload against the pipeline
with and without the wrapper (and against the unmodified baseline before the
change), and all measured numbers SHALL be recorded with this change — the
overhead is accepted for the sake of isolation and is not engineered away at
the cost of it.

#### Scenario: Default-mode pipeline entered inline from a cooperative scope stays default

- **GIVEN** a route whose pipeline was compiled under the default `Tasks`
  selection, invoked inline (direct-style) from inside a cooperative scope
- **WHEN** a parallel EIP inside that route reads the installed mode
- **THEN** it observes `Tasks`, not the enclosing `Cooperative`

#### Scenario: Each pipeline entry carries the host mode

- **GIVEN** a host selection of `Cooperative`
- **WHEN** the mode is read inside each of: the registered route pipeline, the
  explicitly compiled pipeline, the hot-reload-swapped pipeline, the dry-run
  pipeline, the aggregate-split pre pipeline, the aggregate-split post
  pipeline, and the resequencer post-continuation
- **THEN** every site observes `Cooperative`, and removing that site's
  propagation wrapper makes its test fail

#### Scenario: A nested parallel EIP observes the enclosing mode without its own wrapper

- **GIVEN** a host selection of `Cooperative` and, separately, of `Tasks`
- **WHEN** a split nested inside a multicast branch reads the installed mode
- **THEN** it observes the host selection in both cases with no nested
  propagation wrapper installed

#### Scenario: Wrapper overhead is measured and recorded

- **GIVEN** the `pipeline_throughput` workload run on the unmodified baseline,
  and the same workload run with and without the default-mode wrapper on the
  same host after the change
- **WHEN** the measured numbers are compared
- **THEN** all runs' numbers are recorded with this change and the default
  mode's per-exchange behaviour is otherwise unchanged from the native
  baseline

### Requirement: Idempotent consumer clock capability

The system SHALL declare, in the host-capability walk, the clock the
idempotent consumer actually reads. An `idempotent_consumer` step with
`eager: true` SHALL need `MonotonicClock` for its process-local
abandoned-token registry (takeover deadlines and abandon marks, ADR-0105);
the lazy path (`eager: false`) SHALL add no clock of its own. The bound named
idempotent repository SHALL contribute its registry-entry declaration in
place of a fixed state proxy, and the built-in registrations SHALL carry
these classifications: the context builder's default `memory` registration
`MonotonicClock` + `SharedState` (its clock is read on `add`, `claim`,
`take_over`, `commit` and `release` for expired-claim-is-absent and cap
eviction), the `redb` registration `WallClock` + `SharedState` (claim expiry
as Unix wall-clock milliseconds), and the `redis` registration `SharedState`
only (claim expiry is server-side, delegated to the Redis `PX` TTL). A
plain registration SHALL record `Unknown`, and a restricted profile SHALL
reject a route bound to it as an unclassified extension point naming the
repository — an unmet need of the entry is never silently waived. A
restricted profile SHALL reject a route whose idempotent consumer needs a
clock the profile does not provide with the typed `CamelError::HostCapability`
at every admission seam (registration, direct compilation, hot-reload
prepare, dry run); `accepting_unclassified` SHALL NOT waive such a rejection,
because a known capability need is never waived; the native profile SHALL
admit every idempotent route, and this requirement SHALL add no load-time
rejection on native.

#### Scenario: an eager idempotent route without the clock capability is rejected

- **GIVEN** a restricted profile that provides `SharedState` but neither
  clock capability, and a route with an `eager: true` idempotent consumer
  bound to the built-in memory repository
- **WHEN** the route is admitted through `CamelContext::add_route_definition`
- **THEN** registration fails with `CamelError::HostCapability` whose
  violation names the `MonotonicClock` capability at the idempotent step's
  location, and the same route is rejected identically on the direct
  compilation, hot-reload prepare and dry run seams

#### Scenario: no clock need is claimed beyond what the code reads

- **GIVEN** a restricted profile that provides every capability except
  `WallClock`, and an eager idempotent route bound to the memory repository
- **WHEN** the route is admitted
- **THEN** it passes host admission: the eager step claims only
  `MonotonicClock` and the memory entry claims `MonotonicClock` +
  `SharedState`, so withholding the wall clock does not reject it

#### Scenario: a lazy memory-backed idempotent route also needs the monotonic clock

- **GIVEN** a restricted profile that provides `SharedState` but no clock
  capability, and a route with an `eager: false` idempotent consumer bound to
  the memory repository
- **WHEN** the route is admitted
- **THEN** it is rejected with the typed host-capability error naming
  `MonotonicClock`, because the repository's `add` reads the monotonic clock
  on the lazy path as well

#### Scenario: a Redis-backed lazy idempotent route needs no host clock

- **GIVEN** a restricted profile that provides `SharedState` but no clock
  capability, and a route with a lazy idempotent consumer bound to a
  Redis-registered repository
- **WHEN** the route is admitted
- **THEN** it passes host admission: the Redis entry declares no clock, its
  claims expire server-side

#### Scenario: a lazy redb-backed route needs the wall clock but not the monotonic clock

- **GIVEN** a route with an `eager: false` idempotent consumer bound to a
  `redb`-registered repository
- **WHEN** the route is admitted against a restricted profile that provides
  `SharedState` and `MonotonicClock` but not `WallClock`
- **THEN** it is rejected with the typed host-capability error naming
  `WallClock`
- **WHEN** the same route is admitted against a restricted profile that
  provides `SharedState` and `WallClock` but not `MonotonicClock`
- **THEN** it passes host admission: the lazy path claims only the entry's
  `WallClock` + `SharedState`

#### Scenario: an eager Redis-backed route still needs the monotonic clock

- **GIVEN** a restricted profile that provides `SharedState` but no clock
  capability, and a route with an `eager: true` idempotent consumer bound to
  a Redis-registered repository
- **WHEN** the route is admitted
- **THEN** it is rejected with the typed host-capability error naming
  `MonotonicClock`: the entry declares no clock, but the eager step's
  abandoned-token registry does, independently of the backend

#### Scenario: accepting unclassified code does not waive the eager clock

- **GIVEN** a restricted profile configured to accept unclassified code and
  providing `SharedState` but not `MonotonicClock`, and a route with an
  `eager: true` idempotent consumer bound to a plain-registered (undeclared)
  repository
- **WHEN** the route is admitted
- **THEN** the repository's unknown requirement produces no violation, but
  the route is still rejected with the typed host-capability error naming
  `MonotonicClock`: acceptance waives only unknown requirements, never a
  known unmet capability

#### Scenario: the native profile admits every idempotent route

- **GIVEN** `HostProfile::native()` and an eager idempotent route bound to
  any built-in repository
- **WHEN** the route is registered and compiled
- **THEN** host admission passes and runtime behaviour is unchanged; the
  walk change never rejects on native

