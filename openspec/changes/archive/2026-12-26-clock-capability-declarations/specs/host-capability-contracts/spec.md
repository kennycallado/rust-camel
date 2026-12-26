## MODIFIED Requirements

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
| `WireTap` | `DetachedTasks` (detached tap) + producer URI (tap target) |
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
| `Aggregate` | `BackgroundTasks` (completion driver) + `MonotonicClock` (bucket age) + `SharedState` (buckets); correlation and completion expressions walked; closure forms unclassified |
| `Resequence` | `BackgroundTasks` (driver and gap timers) + `MonotonicClock` (InOut warning rate limit) + `SharedState` (ordering buffer) |
| `IdempotentConsumer` | `eager: true` → `MonotonicClock` (abandoned-token takeover deadlines); the bound named repository's declared requirements, resolved through the repository-carrier rule (`Unknown` when the name resolves to nothing); key expression walked; nested steps walked |
| `ClaimCheck` | `SharedState` (repository); key expression walked |
| `Cache` | `SharedState` (repository) + `WallClock` (entry expiry); key expression walked; `on_miss` steps walked |
| `CachePeekStale` | `SharedState` (repository) + `WallClock` (stale-while-revalidate expiry check); key expression walked |
| `CacheInvalidate`, `CacheClear`, `CacheStats` | `SharedState` (repository); expression keys walked |
| `Transacted` | `Transactions` (interactive transaction); nested steps walked |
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
