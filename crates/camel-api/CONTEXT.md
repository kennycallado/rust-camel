# API Contracts

The pure contract crate. Defines the canonical **data types** and **EIP/trait abstractions** that
every other crate depends on — Exchange, Message, Body, CamelError, the Tower `Processor` shape, the
`PipelineOutcome` layer, and the CQRS runtime bus traits. It owns no runtime behavior: it has no
execution engine, no registries, no lifecycle implementation.

> **Scope boundary.** This file is the **type-definition glossary** — the stable contract vocabulary.
> The **behavioral vocabulary** (how these types are executed, the Route lifecycle, RuntimeBus
> semantics, registries) lives in the Runtime context, [`crates/camel-core/CONTEXT.md`](../camel-core/CONTEXT.md).
> When a term means "the shape of the data/contract", define it here; when it means "what the
> runtime does with it", define it in camel-core and cross-link.

## `#[non_exhaustive]` posture

ADR-0049 places this contract crate in its mandatory scope: every `pub enum` is
`#[non_exhaustive]` or carries an `exhaustive-by-contract` exception note. The 62 `pub enum`s
split into:

| Category | Count | Posture |
|---|---|---|
| `#[non_exhaustive]` | 55 | 55 attributed; pre-existing exceptions include `CamelError`, `ConfigValidationError`, `TemplateError`. |
| `exhaustive-by-contract` exception | 7 | `PipelineOutcome` (the ADR-0024 outcome algebra), `ExchangePattern` (the fixed InOnly/InOut MEP dichotomy), `ContentType` (the closed 4-variant cache content-type set matched by out-of-crate CacheService), `TransportId` (the closed security transport set; out-of-crate enforcement matches all variants), `CredentialSource` (the closed credential-source set; out-of-crate camel-auth extraction matches all variants), `AccessMode` (the closed kernel access-mode set; out-of-crate camel-auth enforcement matches all variants), and `AllocatorStat` (the closed 4-variant jemalloc stat-label set emitted by the out-of-crate camel-cli sampler). Each carries a `/// exhaustive-by-contract:` rustdoc note and stays exhaustive. |

New contract enums use `#[non_exhaustive]` from birth; a closed-set exception needs a
`/// exhaustive-by-contract: <rationale>` note. ADR-0049 Rule 3 governs public structs (out of
the enum mandate). Compliance is enforced by `cargo xtask lint-non-exhaustive`.

## Clock

`camel_api::clock` is the target-neutral clock seam. It exposes four free functions
(also re-exported at the crate root):

- `now() -> clock::Instant` returns the current monotonic clock reading.
- `wall_now() -> clock::SystemTime` returns the current wall-clock time.
- `sleep(Duration)` returns an awaitable timer that waits for the given duration.
- `timeout(Duration, future)` resolves to `Result<T, clock::Elapsed>`; the future
  wins when both the future and the deadline are ready.

On native and WASI targets the module re-exports `std::time` and `tokio::time`
unchanged, so sleep and timeout keep Tokio's own semantics. The JavaScript backend
runs only on `wasm32-unknown-unknown`. There only, two duration rules differ from
Tokio: sub-millisecond sleep remainders round up to the next whole millisecond, and
sleeps longer than `i32::MAX` milliseconds are split into chunks. Native and WASI
have neither rule because they pass through to Tokio. Wall-clock and monotonic resolution
are host-provided (JS `Date.now()` is millisecond-granular; native and WASI follow the
platform), and hosts may coarsen them.

On every target, a zero duration sleep is ready at once, `timeout` polls the future
before the timer, and dropping a `sleep` (and so a `timeout`) cancels it. Some JS
hosts freeze the monotonic clock during CPU-only work. For that reason sleep uses a
timer (`setTimeout`) instead of clock arithmetic.

Verification boundary: the JS compile check is deferred (no local wasm target and no
configured CI lane), and JS-host runtime behaviour is UNVERIFIED without a JS host.

## Language

**SpanKindHint**:
Compile-time hint for the OTel `SpanKind` of a step span (`span_kind.rs`).
`#[non_exhaustive]` contract enum, `Default = Internal`; unknown future
variants degrade to `Internal` at the consumption site (per ADR-0049).
Set by the route compiler from the authored `.to` URI scheme: messaging
brokers → `Producer`, request/response + database → `Client`, everything
else → `Internal`.
_Avoid_: span kind (the OTel type), kind

**Exchange**:
The canonical data envelope (`exchange.rs`). Carries an input `Message`, an optional output
`Message`, properties, extensions, error state, an `ExchangePattern`, and optional tracing context.
This crate defines the *type*; the Runtime defines its *lifecycle* (see camel-core CONTEXT.md).
_Avoid_: message (for the whole envelope), event, request, packet

**Message**:
The body+headers container inside an Exchange (`message.rs`). `exchange.input` is always present;
`exchange.output` is set for `InOut` replies. Header-key semantics are the
`message-header-semantics` capability: `header()` matches the stored key exactly; `header_ic()`
matches ASCII case-insensitively with an exact-case winner first and, absent one, the
byte-order-minimum stored key; `set_header()` removes every case-insensitive duplicate and keeps
the caller's spelling verbatim; `remove_header()` removes every case-insensitive duplicate and
returns only the exact-case entry's value; the public `headers` map is a raw escape hatch whose
direct writes bypass normalization, so readers that need case folding use `header_ic()`.
_Avoid_: exchange, payload (the payload is the Message *body*, not the Message), envelope

**Body**:
The payload of a Message (`body.rs`) — bytes, a typed value, or a stream (`StreamBody`).
_Avoid_: content, data, payload (when referring to the whole Message)

**ExchangePattern**:
Enum declaring whether an Exchange expects a reply: `InOnly` (fire-and-forget) or `InOut`
(request-reply).
_Avoid_: MEP, message exchange pattern (use the variant names)

**CamelError**:
The crate-wide error enum (`error.rs`). Variants include domain failures plus control signals like
`ConsumerStopping`. Note: `Stopped` is NOT here — Stop is modeled as `PipelineOutcome::Stopped`
above Tower (ADR-0024).
_Avoid_: error type, failure, exception (use CamelError for the enum)

**HostCapability / HostRequirements / ClassifiedProcessor**:
The host-admission vocabulary (`host_capability.rs`, ADR-0103). `HostCapability` is the
`#[non_exhaustive]` contract enum of what an execution host provides (wall clock, monotonic clock,
timers, concurrency, detached tasks, blocking execution, out-of-process functions, instance-local /
shared / durable state, transactions); `HostRequirements` is `Declared(set) | Unknown`, where
`Unknown` absorbs every union. `ClassifiedProcessor` pairs a processor with the declaration its
constructor vouches for, and `OpaqueProcessor` stays `Unknown`, so a restricted host can reject
unclassified code without inferring anything from an opaque pipeline. A violation reaches the caller
as `CamelError::HostCapability`, carrying the profile name and located violations.
_Avoid_: capability (unqualified — security and component capabilities are the other two words)

**Processor**:
The blanket trait (`trait Processor`) over every Tower
`Service<Exchange, Response = Exchange, Error = CamelError> + Clone + Send + Sync + 'static`. The
universal "one processing step" contract.
_Avoid_: handler, middleware, transformer, step (Step is a DSL/compiled concept, not this trait)

**BoxProcessor**:
The runtime-erased processor type alias:
`tower::util::BoxCloneSyncService<Exchange, Exchange, CamelError>`. The composable unit a Pipeline is
built from. The erased service is `Send + Sync` by construction; a clone is a lock-free virtual
`clone_box()` call. `SyncBoxProcessor` remains as a vestigial newtype pending a separate collapse.
_Avoid_: boxed service, dyn processor

**ProcessorLayer**:
Object-safe factory trait (`layer.rs`) that wraps a `BoxProcessor` in a Tower layer and re-erases
the result behind `CamelError`. A blanket impl covers every `tower::Layer<BoxProcessor>` whose
service is `Clone + Send + Sync + 'static` with a `Send` future and an error convertible into
`BoxError`. That blanket impl forecloses hand-written impls for concrete tower layers (`E0119`), so
a non-qualifying layer needs a newtype. A layer that does not meet the bounds fails to compile at the
`wrap` call site; there is no runtime fallback.
_Avoid_: middleware trait, layer trait (unqualified), wrapper

**LayerFactory**:
Cloneable handle to an `Arc<dyn ProcessorLayer>` (`layer.rs`) stored in builder steps and
`BuilderStep`. `Debug` is redacted to `LayerFactory(...)`; equality is `Arc` pointer identity, not
structural, so two equal-but-distinct layers compare unequal.
_Avoid_: layer holder, middleware factory

**CamelErrorAdapter**:
Tower `Service` shim (`layer.rs`) whose `Error` is `CamelError` over an inner service with
`Error: Into<BoxError>`. `poll_ready` and `call` both operate on the same handle — never on a
per-call clone — because permit-style layers reserve capacity on the handle that called
`poll_ready`. Cloning inside `call` deadlocks those layers under concurrency.
_Avoid_: error mapper, error wrapper

**SegmentProcessor**:
`Service<Exchange, Error = CamelError>` bridge (`layer.rs`) over an `OutcomeSegment`, so
segment-mode pipelines can be wrapped by a `ProcessorLayer`. `Completed` and `Failed` map through
`PipelineOutcome::into_tower_result`; `Stopped(ex)` maps to `Ok(ex)` after unconditionally setting
the `CamelStop` property to true, so `run_steps` re-derives Stop at the next Process step.
_Avoid_: segment service, segment wrapper

**PipelineOutcome**:
Enum (`pipeline_outcome.rs`): `Completed(Exchange) | Stopped(Exchange) | Failed(CamelError)`. Sits
**one layer above Tower** — Tower responses stay `Result<Exchange, CamelError>`. Defined here;
produced by the executor in camel-core. Established by ADR-0024.
_Avoid_: pipeline result, route outcome, step result

**OutcomePipeline / OutcomeSegment**:
`OutcomePipeline` (`outcome_pipeline.rs`) is the trait for structural EIP sub-pipelines that return
`PipelineOutcome` directly; `OutcomeSegment` (`outcome_segment.rs`) is the wrapper struct with
tracing/metrics hooks. Composition helpers live in camel-core. Established by ADR-0025.
_Avoid_: outcome service, segment processor (Segment is the `CompiledStep` variant in camel-core)

**RuntimeCommandBus / RuntimeQueryBus**:
The CQRS control-plane contract traits (`runtime.rs`). Commands mutate route lifecycle; queries
observe it. This crate defines the *ports*; camel-core's `RuntimeBus` implements them. Established by
ADR-0002.
_Avoid_: runtime bus (RuntimeBus is the camel-core implementation, not this trait pair), event bus

**CanonicalRouteSpec**:
The versioned, stable, minimal route contract (`runtime.rs`) used by runtime commands, config
tooling, and hot-reload. Distinct from the full `RouteDefinition` (DSL context). Established by
ADR-0011 / ADR-0016.
_Avoid_: RouteDefinition (that is the full DSL model), route config

**SecurityPolicy / Principal / AuthorizationDecision**:
Route-level authorization contract types (`security_policy.rs`). Defined here so camel-core and
camel-dsl can reference them without depending on the auth service. The decision *sources* (JWT,
permission engines) live in `camel-auth`. Established by ADR-0010.
_Avoid_: auth service, authenticator (those are camel-auth concepts, not these contract types)

**OptionKind**:
Closed enum of supported URI option value types (String, Int, Bool, Float, Duration, Enum, List).
Defined in `component_metadata.rs`.
_Avoid_: option type, parameter type

**UriOption**:
A single URI-parameter definition with builder methods. Includes name, description, kind, required
flag, default value, aliases, deprecation notice, and secret flag. Defined in
`component_metadata.rs`.
_Avoid_: parameter, query param

**ComponentCapabilities**:
Named boolean flags declaring what a component supports (consumer, producer, polling_consumer,
streaming). Defined in `component_metadata.rs`.
_Avoid_: feature flags, component flags

**CapabilityQuery**:
Tri-state query struct for filtering components by capability. Each field is `Option<bool>` —
`None` means "don't care". Defined in `component_metadata.rs`.
_Avoid_: filter, search query

**ComponentMetadata**:
Top-level component descriptor: scheme, schema_version, version, description, uri_syntax,
capabilities, and uri_options. The stable contract that SDK emits, registry indexes, catalog
displays, and tooling consumes. Defined in `component_metadata.rs`.
_Avoid_: component info, component descriptor (use ComponentMetadata for the type)

**ComponentMetadataCatalog**:
Trait defining the query interface for runtime component metadata lookup. Returns owned
`ComponentMetadata` values (references can't span Mutex guards). Defined in `component_metadata.rs`,
implemented by `RuntimeComponentMetadataCatalog` in camel-core.
_Avoid_: metadata store, metadata service

**UriOptionMatch**:
`#[non_exhaustive]` enum describing how a `UriOption` with `pattern: Some(_)` matches URI query
keys. Initial variant: `Prefix { separator: String }`. The `#[non_exhaustive]` posture follows
ADR-0049 (forward-compat: future variants like `Glob` or `Regex` are additive). Defined in
`component_metadata.rs`.
_Avoid_: pattern matcher, match type

**UriOption.pattern**:
Optional `pattern: Option<UriOptionMatch>` field on `UriOption`. When `Some`, the option matches
URI query keys by prefix instead of by exact name; the `name` field becomes a documentation anchor
and does not participate in matching. Serialized with
`#[serde(default, skip_serializing_if = "Option::is_none")]` — absent for legacy options, so
existing JSON output is byte-identical. Defined in `component_metadata.rs`.
_Avoid_: match field, namespace flag

**UriOption::pattern_prefix**:
Consuming builder `UriOption::pattern_prefix(separator: &str) -> Self` that sets
`pattern: Some(UriOptionMatch::Prefix { separator: separator.to_string() })`. Mirrors the
`secret`/`required`/`deprecated` builder shape. Defined in `component_metadata.rs`.
_Avoid_: with_pattern, set_pattern

**IdempotentRepository**:
Key-only pluggable store for the Idempotent Consumer EIP (`trait IdempotentRepository`). `contains()` returns
`Result<bool, CamelError>` (NOT `bool`) — backends (Redis, SQL) propagate transient failures as
`Err`, never as "not a duplicate" (Contract C1). Contract C2 (ADR-0105) fixes the state model: a key is
`Absent | Claimed(token, expiry) | Committed`, `contains` reports `Committed` only, and
`claim`/`take_over`/`commit`/`release` are required token-fenced operations with no default
implementations. Stores keys, not messages: it tracks *which*
messages were seen, not *what* they contained. Payload-bearing storage is `ClaimCheckRepository`, a
distinct trait. Canonical impl: `MemoryIdempotentRepository` in camel-core. Redis backend:
`RedisIdempotentRepository` in the `camel-redis-repo` repository service crate (ADR-0063). Established by ADR-0023.
_Avoid_: idempotent store, dedup store, claim check (that is the payload-bearing trait)

**ClaimCheckRepository**:
Payload-bearing pluggable store for the Claim Check EIP (`trait ClaimCheckRepository`). `set`/`get` work with
whole `Message` payloads (body + headers) — NOT key-only like `IdempotentRepository`. Supports
single-value keys (`set`/`get`/`get_and_remove`) and key-scoped LIFO stacks (`push`/`pop`). The
key-only vs payload-bearing split from `IdempotentRepository` is the central decision of ADR-0028
(each pattern owns its trait; only the `NamedRegistry` wiring is shared). Canonical impl:
`MemoryClaimCheckRepository` in camel-core. Established by ADR-0028.
_Avoid_: claim store, payload cache, idempotent repository (that is the key-only trait)

**CacheRepository**:
TTL cache port for the Caching EIP (`trait CacheRepository`). Stores `CacheEntry { bytes: Vec<u8>, content_type, expires_at }` — materialized bytes, not `Body` (which is not Serialize and includes the un-cacheable `Stream` variant). `get` returns `Ok(None)` on miss OR in-band expiry (never silent on backend failure — Contract C1). `peek_stale` ignores in-band expiry. `set` computes `expires_at` from `ttl`. `invalidate_prefix` has a fail-closed default (`Err` naming the backend, never `Ok(0)`); `RedbCacheRepository` overrides it with range deletion. `stats().await` (async default method, bd rc-22wj) returns `CacheStats` with `peek_stale_served`, `invalidations`, and `bytes: Option<u64>` (`Some(sum)` for redb, `None` for the memory backend). Distinct from `IdempotentRepository` (key-only) and `ClaimCheckRepository` (payload-owning, no expiry). Canonical impls: `MemoryCacheRepository` (moka) and `RedbCacheRepository` in camel-core. Redis backend: `RedisCacheRepository` in the `camel-redis-repo` repository service crate (ADR-0063). Established by ADR-0056.
_Avoid_: cache store, payload cache, idempotent repository (that is the key-only trait)

**EndpointUri**:
Authoring-boundary value type holding `scheme`, `path`, `params: BTreeMap<String,String>` and the raw query bytes. Constructed via `try_from_uri_and_params` (fail-closed on duplicate keys across query and params); `to_canonical_string` renders deterministically (raw query byte-for-byte first, params appended sorted, pinned percent-encoding); `to_redacted_string` masks secret-flagged, unresolved, and unknown-scheme options plus userinfo credentials. Never serialized across the persistence boundary; `Debug` is redacting (ADR-0051 `redacting-wrapper`).
_Avoid_: URI wrapper (vague), parsed URL (implies full RFC 3986 semantics)

**EndpointUriError**:
Typed error for `EndpointUri` construction: `DuplicateKey`, `MissingScheme`, `EmptyQueryKey`, `InvalidParamKey`. Converts into `CamelError::EndpointUri`.
_Avoid_: stringly Config errors for URI merge failures

**redact**:
Canonical string-based URL redaction for diagnostic surfaces (`redact.rs`, ADR-0051): masks userinfo in every authority window as `***`. A window begins after a maximal run of `/` and `\`; backslash-bearing runs open only behind an RFC 3986 scheme prefix. Replaces query/fragment content with `?[redacted]`/`#[redacted]` sentinels and caps at 256 bytes on a UTF-8 char boundary. Operates on raw URL strings that may be malformed or hostile; it never parses. Variants: `redact_url` (strict), `redact_url_fail_closed` (wholesale `[redacted]` when any window carries `@`), `redact_url_with_query_allowlist` (per-key query redaction, benign keys stay visible; masks percent-encoded credential shapes under benign keys), `window_has_at_sign` (guard). Consumed by camel-config, camel-jms, and camel-http diagnostic surfaces. Distinct from `EndpointUri` `to_redacted_string`, which redacts the catalog-driven authored-URI layer.
_Avoid_: URL sanitizer, endpoint redaction (that is `to_redacted_string`)

**MetricsCollector**:
The metrics emission contract (`metrics.rs`): five exchange-lifecycle methods
(duration, errors, exchanges, queue depth, circuit-breaker transitions), two
defaulted label-passing methods (histogram, counter), a defaulted
histogram-bucket declaration (`declare_histogram`, applied by backends at
family/provider construction), and fourteen defaulted
observability-semantics methods — retry attempts, breaker rejections, route
state (set/clear), build info, uptime, component operations, pinned client
cache (size, hit, miss), allocator memory, master leadership, and instrument
declaration/query (`declare_instrument`, `declared_instrument`) — all
defaulting to no-op (the query defaulting to `None`) so out-of-tree
implementations keep compiling. Implementations
integrate Prometheus, OpenTelemetry, or test recorders. Emission sites hold
this trait object; they never hold a concrete backend. Ownership and
double-count rules live in ADR-0066.
_Avoid_: metrics sink, metrics interface (vague)

**ComponentMetrics**:
Component-scoped facade (`component_metrics.rs`) over a late-bound collector handle. The component identity is fixed at construction (`Arc<str>`), so `observe(operation, failed)` cannot rename it. `enabled` is the per-component effective switch snapshot taken at construction: when it is true, `observe` emits `camel_component_operations_total{component,operation,outcome}`; failures ALWAYS forward to the non-disableable error family as `e:{component}:{operation}`, even when the switch is off. `ComponentMetricsLevers` (`enabled`, `components`, `overrides: Arc<BTreeMap<String,bool>>`) owns the precedence `enabled && overrides.get(component).unwrap_or(components)` and lives in camel-api because camel-api cannot depend on camel-core. Components obtain a handle via `RuntimeObservability::component_metrics(component)`; one handle is cheap to clone and may be shared by objects built from one connection. Wiring BOTH this facade and `retry_async(metrics=Some)` at one boundary is forbidden (ADR-0066).
_Avoid_: component metrics helper, metrics facade (say ComponentMetrics)

**MetricsHandle**:
Late-bound swap-cell collector (`metrics.rs`), one per context: it seeds itself
with `NoOpMetrics` and implements `MetricsCollector` by delegating to whatever
is currently stored, so emission sites can hold it before any real collector
exists. `MetricsHandle::register` composes the new collector over the stored
one — never replaces — and registering the same collector Arc twice is a no-op
(pointer-equality membership check), so wiring one collector through two
builder paths cannot double-count. camel-core seeds a single shared handle into
the context slot, the route controller tracer path, and the RuntimeBus; late
registrations flow through it without re-snapshotting.
_Avoid_: metrics registry, metrics slot, metrics service handle

**CompositeMetricsCollector**:
A `MetricsCollector` that fans every observation out to its member collectors in
registration order (`metrics.rs`). Built by `MetricsHandle::register`: the
second registration stores a composite of `[first, second]`, and a third
composes over that composite — ordering and prior observation are preserved
(composition, not replacement).
_Avoid_: metrics multiplexer, chained collector, collector list

## Splitter

**SplitExpression**:
The fallible split expression alias (`splitter.rs`):
`Arc<dyn Fn(&Exchange) -> Result<Vec<Exchange>, CamelError> + Send + Sync>`.
A split expression returns a `Result`. A wrong-type body yields
`CamelError::TypeConversionFailed` before fragmentation. The error message
names the expression, the received body type, and the fix: add an unmarshal step before split.
_Avoid_: split function, split closure (use SplitExpression for the alias)

**split_body_lines**:
Built-in split expression that fragments a text body per line. A `Body::Empty`
body passes through with zero fragments. Any other body type errors with
`CamelError::TypeConversionFailed` and the unmarshal hint.
_Avoid_: line splitter

**split_body_json_array**:
Built-in split expression that fragments a JSON array body per element. A
`Body::Empty` body and an empty array pass through with zero fragments. A
non-array JSON body and any other body type error with
`CamelError::TypeConversionFailed` and the unmarshal hint.
_Avoid_: json array splitter

**split_body**:
The infallible custom split closure. Its bound stays `Fn(&Body) -> Vec<Body>`;
the returned closure wraps the fragments in `Ok`. Custom closures own their
type policy and stay infallible. An empty `Vec` from a custom closure keeps
pass-through semantics.
_Avoid_: custom splitter

## Example dialogue

> "Where is `Exchange` defined, and where is its lifecycle?"
> "The `Exchange` type is defined here in camel-api (`exchange.rs`). What happens to it at runtime —
> the UnitOfWork wrap, Route pipeline execution, completion hooks — is behavioral vocabulary and
> lives in camel-core's CONTEXT.md."
>
> "Why is `Stopped` not a `CamelError` variant?"
> "Because Stop is successful control flow, not an error. It is `PipelineOutcome::Stopped`, which
> sits one layer above Tower. Tower `Service<Exchange>` responses stay `Result<Exchange, CamelError>`.
> See ADR-0024."
>
> "I need to add a route-level auth check. Which crate owns the types?"
> "The contract types (`SecurityPolicy`, `Principal`, `AuthorizationDecision`) are here in camel-api.
> The enforcement boundary (`SecurityPolicyLayer`) is in camel-core; the decision sources (JWT, OIDC,
> permission engines) are in camel-auth."
