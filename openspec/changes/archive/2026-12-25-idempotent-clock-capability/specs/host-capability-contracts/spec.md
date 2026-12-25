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
| `Resequence` | `BackgroundTasks` (driver and gap timers) + `SharedState` (ordering buffer) |
| `IdempotentConsumer` | `eager: true` → `MonotonicClock` (abandoned-token takeover deadlines); the bound named repository's declared requirements, resolved through the repository-carrier rule (`Unknown` when the name resolves to nothing); key expression walked; nested steps walked |
| `ClaimCheck` | `SharedState` (repository); key expression walked |
| `Cache` | `SharedState` (repository) + `WallClock` (entry expiry); key expression walked; `on_miss` steps walked |
| `CachePeekStale`, `CacheInvalidate`, `CacheClear`, `CacheStats` | `SharedState` (repository); expression keys walked |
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

## ADDED Requirements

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

