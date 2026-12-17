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
| `IdempotentConsumer` | `SharedState` (repository); key expression walked; nested steps walked |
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

