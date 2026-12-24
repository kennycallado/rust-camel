# Processor

EIP (Enterprise Integration Pattern) processors implemented as Tower middleware services. Each
processor compiles from a DSL Step and is composed into the route pipeline.

## EIP catalog

| Module | Processor / concern | Type | Source |
|---|---|---|---|
| `aggregator` | Aggregate | stateful routing / aggregation | `src/aggregator.rs` (`impl AggregatorService`, `fn poll_ready`, `fn call`): defaults are max_buckets=10_000 and bucket_ttl=300s. The background TTL sweep starts lazily on the first `poll_ready` and is managed via `StepLifecycle::start`/`shutdown` (ADR-0022): `shutdown` cancels the sweep token + aborts the handle; `start` resets both so the sweep respawns on route restart. The sweep token is seeded from the constructor's `route_cancel` but lives in an internal swappable cell (`sweep_cancel`), independent of any externally-threaded token. Inline eviction in `call` remains active before the sweep starts (Batch 1 R3-C1). |
| `cache_eip` | Cache | stateful caching (ADR-0056) | `src/cache_eip.rs` (`CacheService`, `CacheInvalidateService`, `CachePeekStaleService`): OutcomePipeline-backed lookup → on-miss sub-pipeline → write-back. HIT short-circuits; MISS runs body and stores result (subject to `max_entry_bytes`); `coalesce_misses` coalesces concurrent misses on the same key (singleflight). `ttl` propagated to repository `set`. `CacheInvalidateService` removes a single key or a whole namespace (via `key_prefix`). `CachePeekStaleService` serves a post-expiry stale entry, with an optional `on_miss` knob (`"stop"` default or `"continue"`) and sets `CamelCachePeekHit`/`CamelCachePeekStale` exchange properties. |
| `choice` | Choice | conditional routing | `src/lib.rs:3` |
| `circuit_breaker` | CircuitBreaker gate | fault tolerance | `src/lib.rs:4` |
| `claim_check` | Claim Check | stateful repository stash/retrieve (ADR-0046 retro-exempt) | `src/lib.rs:5` |
| `content_enricher` | Enrich / PollEnrich | enrichment | `src/lib.rs:6` |
| `content_negotiation` | ContentNegotiationProcessor | header-only media negotiation gate (REST strict 415/406) | `src/lib.rs:7`: verdict injected as a `ContentNegotiationCheck` closure at compile time (keeps camel-processor free of a camel-dsl dependency); reads only `Content-Type`/`Accept` via case-insensitive header lookup — never touches the body (no polling, no materialization); on `Ok` the exchange passes through unchanged, on `Err` the negotiation error (`UnsupportedMediaType`/`NotAcceptable`) propagates. |
| `convert_body` | ConvertBodyTo | transformation | `src/lib.rs:8` |
| `data_format` | built-in data formats | marshal / unmarshal support | `src/lib.rs:9` |
| `delayer` | Delay | timing | `src/lib.rs:10` (header-derived delay clamped to max_delay_ms, default 3_600_000 — Batch 1 H12) |
| `do_try` | doTry / catch | error-handling block | `src/lib.rs:11` |
| `dynamic_router` | DynamicRouter | dynamic routing | `src/lib.rs:13` |
| `dynamic_set_header` | DynamicSetHeader | transformation | `src/lib.rs:14` |
| `dynamic_set_property` | DynamicSetProperty | transformation | `src/lib.rs:15` |
| `endpoint_pipeline` | EndpointPipelineService | endpoint resolution / cache | `src/lib.rs:16` |
| `enrichment_strategy` | EnrichmentStrategy helpers | enrichment | `src/lib.rs:17` |
| `error_handler` | RouteErrorHandler + legacy ErrorHandlerLayer | error handling | `src/lib.rs:18` |
| `filter` | Filter | conditional routing | `src/lib.rs:19` |
| `idempotent_consumer` | Idempotent Consumer | stateful dedup via repository (ADR-0046 retro-exempt) | `src/lib.rs:20` |
| `json_schema_validate` | Validate (JSON Schema) | schema validation | `src/lib.rs:22` |
| `load_balancer` | LoadBalancer | load balancing / failover | `src/lib.rs:23` |
| `log` | Log / DynamicLog | observability | `src/lib.rs:24` |
| `loop_eip` | Loop | repeated routing | `src/lib.rs:25` (Count(n) clamped to config.max_iterations, default MAX_LOOP_ITERATIONS=10_000 — configurable per-step per ADR-0039) |
| `map_body` | MapBody | transformation | `src/lib.rs:26` |
| `marshal` | Marshal / Unmarshal | data format transformation | `src/lib.rs:27` |
| `mime_splitter` | MIME Splitter | attachment extraction (ADR-0094) | `src/lib.rs:29` (`split_mime_bytes`, `MimeSplitConfig`): one fragment per decoded attachment part, text/HTML bodies and multipart containers skipped; `max_parts` default 100, `max_part_size` default input length, optional `content_types` allowlist applied before the part cap; names/types/IDs sanitized and capped at 255 bytes; `message/rfc822` is one raw fragment without recursion; no decompression. |
| `multicast_segment` | MulticastSegment | fan-out routing | `src/lib.rs:29` |
| `recipient_list` | RecipientList | dynamic recipient routing | `src/lib.rs:30` (expression capped to max_recipients, default 1_000 — Batch 1 H13). Zero-success contract: when at least one recipient is called and zero return Ok, the result is `Err(last_error)` (ADR-0058), never `Ok(original)`. A parallel-mode recipient panic maps to a representative `ProcessorError` (`recipient task panicked`); under `stop_on_exception=true` it triggers early termination like an ordinary error (primary failure preserved; a task cancelled by `abort_all` is never reported as a panic); under `stop_on_exception=false` it participates in the representative-error/zero-success accounting (spec: segment-outcome-composition, bd rc-u1cak.2). |
| `resequencer` | Resequencer (batch/stream) | stateful reorder; continuation boundary (ADR-0029) | `src/lib.rs:32` |
| `routing_slip` | RoutingSlip | dynamic routing | `src/lib.rs:33` |
| `sampling` | Sampling | deterministic 1-of-N (period>0 enforced at build) | `src/lib.rs:34` |
| `script_mutator` | ScriptMutator | script-backed mutation | `src/lib.rs:35` |
| `security_policy_layer` | SecurityPolicyLayer | pre-pipeline authorization, carrier-only strict mode (ADR-0061: evaluates the kernel-minted typed carrier; raw Bearer without a carrier is denied) | `src/lib.rs:36`; ADR-0010, ADR-0061 |
| `set_body` | SetBody | transformation | `src/lib.rs:37` |
| `set_header` | SetHeader | transformation | `src/lib.rs:38` |
| `set_property` | SetProperty | transformation | `src/lib.rs:39` |
| `sort` | Sort | body array sort (no per-call size cap — audit M8) | `src/lib.rs:40` |
| `splitter` | Split metadata | `CAMEL_SPLIT_*` property keys shared with `SplitSegment` | `src/lib.rs:42` |
| `stop` | CompiledStep::Stop | control-flow Stop (ADR-0024) | `CompiledStep` variant (not a `pub mod`); ADR-0025 |
| `stream_cache` | StreamCache | body materialization | `src/lib.rs:43` |
| `stream_codec` | StreamSplitCodec implementations | streaming split support | `src/lib.rs:44` |
| `streaming_splitter` | Streaming Split | streaming splitter | `src/lib.rs:46` |
| `throttler` | Throttle | rate limiting | `src/lib.rs:47` (try_new returns Err on max_requests=0 or period=0 — Batch 1 D-M8) |
| `validate` | Validate (predicate) | predicate validation wrapper | `src/lib.rs:48` |
| `wire_tap` | WireTap | fire-and-forget side route with bounded-admission semaphore (max_concurrent cap, CallerRuns at bound) | `src/lib.rs:49` |
| `zip_splitter` | ZipSplitter | archive splitting | `src/lib.rs:52` |
| `tar_splitter` | TarSplitter | TAR and TAR.GZ archive splitting (entry-per-exchange, bounded caps per ADR-0038) | `src/lib.rs:48` |
| `archive_splitter` | shared archive splitting core (`DuplicatePolicy`, caps, stream helpers; private module) | archive splitting | `src/lib.rs:2` |

## Structural EIP Segments

Phase 4 (ADR-0025) migrated structural EIPs from Tower services returning `Err(CamelError::Stopped)` to `OutcomePipeline` implementations that return `PipelineOutcome` directly. Each wraps its body as an `OutcomeSegment` and is stored in a `CompiledStep::Segment` variant.

| Segment | Module | Description |
|---------|--------|-------------|
| `FilterSegment` | `filter` | Conditional routing — if predicate matches, runs body; else skips. Stop from body propagates to outer pipeline. |
| `ChoiceSegment` | `choice` | Conditional routing — evaluates `when` clauses in order; first match runs its body. Stop from body propagates. |
| `LoopSegment` | `loop_eip` | Repeated routing — runs body configured number of times (or until Stop). Stop from body breaks immediately. |
| `ThrottleSegment` | `throttler` | Rate limiting — delays body execution to enforce max throughput. Stop from body propagates. |
| `DoTrySegment` | `do_try` | Error-handling block — runs body; on error, matches `catch` clauses. A `Handled` or `Continued` catch clears the exchange error before `finally` runs; `Handled` also sets `CamelExceptionHandled`. Stop from body or catch propagates. |
| `SplitSegment` | `split_segment` | Splitting / aggregation — splits Exchange by expression, runs body per fragment, aggregates results. Stop from body returns `Stopped(fragment_ex)`, skips aggregation. Any failed fragment (returned `Failed` or panicked) fails the split with the index-selected error; a parallel-mode fragment panic maps to a representative `Failed(ProcessorError)` eligible as `last_error` (spec: segment-outcome-composition, bd rc-u1cak.1). This is the only eager Split implementation. |
| `StreamingSplitSegment` | `streaming_split_segment` | Streaming split — same semantics as `SplitSegment` but processes a lazy byte stream. Stop drops the underlying stream and returns `Stopped(fragment_ex)`. |
| `MulticastSegment` | `multicast_segment` | Fan-out routing — sends Exchange to multiple endpoints in parallel or sequentially. Stop from any branch propagates to outer pipeline. Partial success (stopOnException=false) aggregates successful branches only; zero-success returns Failed (ADR-0058). A parallel-mode branch panic maps to a representative `Failed(ProcessorError)` counted in the partial-success accounting (spec: segment-outcome-composition, bd rc-f88o). |
| `LoadBalanceSegment` | `load_balancer` | Load balancing / failover — selects one endpoint per strategy (round-robin, random, failover). Stop from selected branch propagates. |
| `IdempotentConsumerSegment` | `idempotent_consumer` | Dedup — backed by `Arc<dyn IdempotentRepository>` (`camel-api/src/idempotent.rs:164`); computes message id via `MessageIdSource`, resolves an absent or empty key through `OnMissingKey` (fail by default, process forwards with a warning; an empty key is never registered), composes an optional `namespace` into `{namespace}:{key}` after the missing-key decision and before any repository operation. Lazy mode checks `contains(key)`, runs the body and records the key on first sighting, and skips the body on duplicate with the property and counter below. Eager mode claims the key with a fresh owner token before the child, commits on `Completed`/`Stopped` or on an explicit at-most-once failure, and releases on a failed child by default; a committed key is a duplicate and a live foreign claim fails loudly. Claim ownership, takeover and `reservation_ttl` (300 s default, 1 s..=24 h) per ADR-0105. Stop from body propagates. |

A Choice with two or more `when` clauses in the same language that supports group evaluation compiles to `ChoiceGroupSegment`, which evaluates one `PredicateGroup` per message and keeps the `ChoiceSegment` first-match, body, and error contract.

## Public API surface (v1.0 freeze)

Status values: `stable` means normal public API, and `legacy-pending-removal` means retained only for a documented migration window.

| Export | Status | Source | Notes |
|---|---|---|---|
| `AggregatorService` | stable | `pub use aggregator::AggregatorService` | Aggregate EIP service. |
| `ChoiceSegment`, `WhenClause`, `WhenClauseSegment` | stable | `pub use choice::{...}` | Choice EIP. |
| `CircuitBreakerDecision`, `CircuitBreakerGate`, `CircuitBreakerLayer`, `CircuitBreakerService` | stable | `pub use circuit_breaker::{...}` | Circuit Breaker gate as a Tower layer/service; both remain fully supported public API. |
| `ClaimCheckOp`, `ClaimCheckService`, `KeyExpression` | stable | `pub use claim_check::{...}` | Claim Check EIP. |
| `CacheService`, `CacheInvalidateService`, `CachePeekStaleService`, `CacheClearService`, `CacheStatsService`, `CacheInvalidateTarget`, `CAMEL_CACHE_INVALIDATED_COUNT` | stable | `pub use cache_eip::{...}` | Cache EIP. Outcome-aware segment for lookup, invalidation, stale-serving, clear, and stats (awaited async `stats()` on the port, bd rc-22wj). |
| `EnrichService`, `PollEnrichService` | stable | `pub use content_enricher::{...}` | Enrich / pollEnrich. |
| `ContentNegotiationProcessor`, `ContentNegotiationCheck` | stable | `pub use content_negotiation::{...}` | Header-only media negotiation gate; verdict injected as a check closure at compile time; never touches the body (REST strict 415/406). |
| `ConvertBodyTo` | stable | `pub use convert_body::ConvertBodyTo` | Body conversion. |
| `CsvConfig`, `CsvDataFormat`, `QuoteMode`, `RecordSeparator`, `CAMEL_CSV_HEADER_RECORD`, `JsonConfig`, `JsonDataFormat`, `FormConfig`, `FormDataFormat`, `XmlConfig`, `XmlDataFormat`, `ZipConfig`, `ZipDataFormat`, `builtin_data_format`, `builtin_data_format_with_config` | stable | `pub use data_format::{...}` | Built-in data formats, resolved by the built-in factory as `json`, `csv`, `form`, `xml`, and `zip`. CSV added per ADR-0030. `form` is the `application/x-www-form-urlencoded` format with bounded `max_fields`/`max_bytes` caps. Configurable DoS caps per ADR-0038. |
| `GzipConfig`, `GzipDataFormat`, `TarConfig`, `TarDataFormat`, `TarGzConfig`, `TarGzDataFormat` | stable | `pub use data_format::{...}`; `struct GzipConfig`, `struct GzipDataFormat`, `struct TarConfig`, `struct TarDataFormat`, `struct TarGzConfig`, `struct TarGzDataFormat` | Archive data formats resolved by the built-in factory as `tar`, `gzip`, and `tar.gz`, with bounded input/output caps per ADR-0038. `tar` marshals one `payload` regular-file entry and unmarshals the first regular-file entry fully in memory (`allow_multi_entry` policy; non-regular entries are never followed and no filesystem path is accessed). `gzip` is a standalone bounded GZIP format over materialized bytes. `tar.gz` applies the `tar` entry policy to a gzip-compressed TAR stream and is wire-compatible with composed `tar` then `gzip` in both directions. The `tar_splitter` emits one exchange per regular-file entry (`TarSplitConfig`, bounded caps, `DuplicatePolicy` default `AllowWithIndex`); no disk extraction anywhere. |
| `Base64Config`, `Base64DataFormat`, `HexConfig`, `HexDataFormat` | stable | `pub use data_format::{...}` | Byte-to-text codecs resolved by the built-in factory as `base64` (standard alphabet, padding) and `hex` (lowercase; either case accepted on input), with `max_input_size`/`max_decoded_size` caps per ADR-0038. Decode errors are mapped, sanitized diagnostics (offset/length class), never engine Display text or payload. |
| `DelayerService` | stable | `pub use delayer::DelayerService` | Delay EIP. |
| `CatchMatcher` | stable | `pub use do_try::CatchMatcher` | doCatch clause matcher shared by `DoTrySegment`. |
| `CatchClauseSegment`, `DoTrySegment`, `FinallyClauseSegment` | stable | `pub use do_try_segment::{...}` | Outcome-aware doTry segment. |
| `DynamicRouterService` | stable | `pub use dynamic_router::DynamicRouterService` | Dynamic router. |
| `DynamicSetHeader`, `DynamicSetHeaderIfAbsent`, `DynamicSetHeaderLayer` | stable | `pub use dynamic_set_header::{...}` | Header mutation. |
| `DynamicSetProperty`, `DynamicSetPropertyLayer` | stable | `pub use dynamic_set_property::{...}` | Property mutation. |
| `EndpointPipelineService` | stable | `pub use endpoint_pipeline::EndpointPipelineService` | Endpoint resolver/cache wrapper. |
| `EnrichmentStrategy`, `ThrowOnNoPoll`, `UseEnrichedBody` | stable | `pub use enrichment_strategy::{...}` | Enrichment merge strategy. |
| `DefaultRouteErrorHandler`, `RouteErrorHandler`, `invoke_processor` | stable | `pub use error_handler::{...}` | ADR-0019 in-pipeline handler API. |
| `ErrorHandlerLayer`, `ErrorHandlerService` | stable | `pub use error_handler::{...}`; `struct ErrorHandlerLayer`, `struct ErrorHandlerService` | Legacy Tower layer/service for in-pipeline error handling; prefer `RouteChannelService` + `DefaultRouteErrorHandler` per ADR-0019 for new code. |
| `FilterSegment` | stable | `pub use filter::FilterSegment` | Filter EIP. |
| `IdempotentConsumerSegment`, `MessageIdSource`, `OnMissingKey`, `validate_idempotent_namespace`, `parse_reservation_ttl`, `DEFAULT_RESERVATION_TTL` | stable | `pub use idempotent_consumer::{...}` | Repository-backed idempotent consumer. `OnMissingKey` is the missing-key policy (`fail` default, `process`). `validate_idempotent_namespace` is the single source of the namespace rule (`^[A-Za-z0-9._-]{1,64}$`), used by route compile and re-checked by the constructor. `fn parse_reservation_ttl` is the single source of the `reservation_ttl` rule (absent → `DEFAULT_RESERVATION_TTL`, 300 s; bounds 1 s..=24 h), called by the camel-core step compiler; camel-dsl passes the value through and surfaces the error at load. |
| `compose_divert` | stable | `pub use intercept_compose::compose_divert` | Divert composition — copy stage in front of a real producer (ADR-0064). |
| `JsonSchemaValidateService` | stable | `pub use json_schema_validate::JsonSchemaValidateService` | JSON Schema validation. |
| `LoadBalanceSegment` | stable | `pub use load_balancer::LoadBalanceSegment` | Load balancer EIP. |
| `LogLevel`, `LogProcessor` | stable | `pub use log::{...}` | Log EIP. |
| `CAMEL_LOOP_INDEX`, `CAMEL_LOOP_SIZE`, `LoopSegment` | stable | `pub use loop_eip::{...}` | Loop EIP metadata and segment. |
| `MapBody`, `MapBodyLayer` | stable | `pub use map_body::{...}` | Body mapping. |
| `MarshalService`, `UnmarshalService` | stable | `pub use marshal::{...}` | Data format transform. |
| `CAMEL_MULTICAST_COMPLETE`, `CAMEL_MULTICAST_INDEX`, `MulticastSegment` | stable | `pub use multicast_segment::{...}` | Multicast metadata and the outcome-aware multicast segment. |
| `RecipientListService` | stable | `pub use recipient_list::RecipientListService` | Recipient list EIP. |
| `RoutingSlipService` | stable | `pub use routing_slip::RoutingSlipService` | Routing slip EIP. |
| `SamplingService` | stable | `pub use sampling::SamplingService` | Sampling EIP. |
| `ScriptMutator` | stable | `pub use script_mutator::ScriptMutator` | Script mutation. |
| `SecurityPolicyLayer`, `SecurityPolicyService` | stable | `pub use security_policy_layer::{...}` | Pre-pipeline authorization per ADR-0010. |
| `SetBody`, `SetBodyLayer` | stable | `pub use set_body::{...}` | Body mutation. |
| `SetHeader`, `SetHeaderIfAbsent`, `SetHeaderLayer` | stable | `pub use set_header::{...}` | Header mutation. |
| `SetProperty`, `SetPropertyLayer` | stable | `pub use set_property::{...}` | Property mutation. |
| `SortExpression`, `SortKey`, `SortService` | stable | `pub use sort::{...}` | Body sort EIP. |
| `SplitSegment` | stable | `pub use split_segment::SplitSegment` | Split EIP. |
| `StreamCacheService` | stable | `pub use stream_cache::StreamCacheService` | Stream body materialization. |
| `StreamingSplitSegment` | stable | `pub use streaming_split_segment::StreamingSplitSegment` | Streaming Split EIP. |
| `ThrottleSegment` | stable | `pub use throttler::ThrottleSegment` | Throttle EIP. |
| `ValidateService` | stable | `pub use validate::ValidateService` | Predicate validation. |
| `WireTapConfig`, `WireTapLayer`, `WireTapLifecycle`, `WireTapService` | stable | `pub use wire_tap::{...}` | WireTap EIP; poll_ready migrated per ADR-0019. `WireTapLifecycle` is the lifecycle handle for graceful-drain-then-abort teardown (ADR-0022). |
| `BatchPolicy`, `StreamPolicy`, `PassthroughPolicy`, `ResequencePolicy`, `ResequencerConfig`, `ResequencerService` | stable | `pub use resequencer...` | Resequencer policies, config, and service. |

## poll_ready contract

ADR-0019 requires processors whose errors are routable/recoverable events to avoid treating Tower readiness errors as permanent service breakage. Those processors MUST return `Ready(Ok(()))` from `poll_ready` and defer endpoint readiness to `call()`. ADR-0010 is the explicit exception for `SecurityPolicyService`: pre-pipeline authorization faults must surface before data-plane processing.

| Processor | poll_ready behavior | Status | Rationale / source |
|---|---|---|---|
| `ErrorHandlerService` | preserves `Pending`, maps readiness `Err` to `Ok(())` | migrated | Deprecated compatibility shell still follows ADR-0019. See `fn poll_ready` in `impl Service<Exchange> for ErrorHandlerService`. |
| `AggregatorService` | starts the TTL sweep lazily, then returns `Ready(Ok(()))` | migrated | Readiness does not probe an endpoint. `call` owns aggregation state and also performs inline TTL eviction. See `fn poll_ready` and `fn call` in `impl Service<Exchange> for AggregatorService`. |
| `RecipientListService` | `Ready(Ok(()))` unconditional | migrated | Dynamic recipients resolve and check readiness in `call()`. See `fn poll_ready` and `fn call` in `impl Service<Exchange> for RecipientListService`. |
| `WireTapService` | `Ready(Ok(()))` unconditional | migrated | Fire-and-forget tap readiness is checked inside the tap task; the main route never blocks on the tap (ADR-0019). See `fn poll_ready` in `impl Service<Exchange> for WireTapService`. |
| `SecurityPolicyService` | delegates to inner service | excluded | Authz faults are outside normal EIP recovery per ADR-0010. See `fn poll_ready` in `impl Service<Exchange> for SecurityPolicyService`. |

## Language

**StreamSplitCodec**:
Trait in `stream_codec.rs` that splits a byte stream into fragment Exchanges. Takes a `StreamSplitInput` (parent Exchange + byte stream + metadata) and produces a `Stream<Item = Result<Exchange>>`. Built-in implementations:
- `NdjsonCodec` — splits on newline-delimited JSON boundaries, parses each line as JSON into the fragment body.
- `LinesCodec` — splits on newline boundaries, each line becomes the fragment body as a UTF-8 string.
- `ChunksCodec` — splits into fixed-size byte chunks (requires `chunk_size` in config).
- `Auto` — resolves format from `StreamMetadata.content_type` (`application/x-ndjson` → Ndjson, `text/plain` → Lines, `application/octet-stream` → Chunks).

**CamelStreamOrigin**:
Exchange property (`"CamelStreamOrigin"`) set on each fragment to trace it back to the parent stream. Value is a UUID generated once per `StreamSplitInput`.

**CamelStreamSourceContentType**:
Exchange property (`"CamelStreamSourceContentType"`) set on each fragment carrying the original stream's content type.

**CamelStreamOffset**:
Exchange property (`"CamelStreamOffset"`) set on each fragment — monotonically increasing zero-based index of the fragment within the stream.

**CamelStreamBatchSize**:
Exchange property (`"CamelStreamBatchSize"`) set on each fragment — total number of fragments expected in this batch (not set for streaming splits where count is unknown).

**CamelCsvHeaderRecord**:
Exchange header key (`"CamelCsvHeaderRecord"`) populated by `CsvDataFormat::unmarshal_in_exchange` when `CsvConfig.capture_header_record=true`. Value: `Value::Array` of `Value::String` containing the CSV header keys. Independent of `use_maps` mode.

**CamelCachePeekHit**:
Exchange property (`"CamelCachePeekHit"`) set by `CachePeekStaleService` on a hit and on both miss arms. Value is `true` when an entry exists for the key (fresh or stale) and `false` when the key is absent. On a miss with `on_miss: "stop"` the branch stops with the property set. Not set when the key expression resolves to `None`. Source: `src/cache_eip.rs`.

**CamelCachePeekStale**:
Exchange property (`"CamelCachePeekStale"`) set by `CachePeekStaleService` on a hit and on both miss arms. Value is `true` when the served entry's `expires_at` has elapsed at evaluation time and `false` when the entry is fresh or absent. Not set when the key expression resolves to `None`. Source: `src/cache_eip.rs`.

**CamelCacheInvalidatedCount**:
Exchange property (`"CamelCacheInvalidatedCount"`) set by `CacheInvalidateService` after a successful invalidation. Value is the number of entries removed: always `1` for exact-key removal (absence is not observable by the backend) and the backend-reported count for a namespace purge. Not set when the key/prefix expression resolves to `None` or the backend reports an error. Source: `src/cache_eip.rs`.

**StreamSplitInput**:
Groups the parent Exchange, the byte stream (`Pin<Box<dyn Stream<Item = Result<Bytes, CamelError>>>>`), and `StreamMetadata` into one argument for `StreamSplitCodec::split`.

**Header exclusion**:
`fragment_stream_exchange` strips `Content-Length` and `Content-Type` from fragment headers. These headers belong to the parent stream body, not individual fragments. See `fn fragment_stream_exchange` in `src/stream_codec.rs`.

**fragment_stream_exchange**:
Wraps `fragment_exchange` (camel-api) with stream-specific header exclusion. Used by all three built-in codecs to create each fragment Exchange from the parent Exchange and a parsed body.

YAML example (streaming NDJSON split):

```yaml
- split:
    streaming: true
    stream:
      format: ndjson
    steps:
      - to: "log:fragment"
```

**compose_divert**:
Composes a divert copy stage with a real producer. `fn compose_divert` in `src/intercept_compose.rs` takes a `WireTapService` copy stage and a `BoxProcessor` real stage and returns a `BoxProcessor` that runs the copy first (detached or inline under saturation, failures suppressed) then drives `real.ready()` and `real.call()` and returns the real outcome verbatim. It follows Tower `Service` semantics and the WireTap outcome isolation. Used in production by the camel-core `To` compiler (`compile_divert` in `crates/camel-core/src/lifecycle/adapters/step_compilers/endpoints.rs`) for `DivertCopyTo` interception, and by the unit tests in `src/intercept_compose.rs`. Source: `src/intercept_compose.rs` (`fn compose_divert`, `struct DivertService`). Established by ADR-0064.
_Avoid_: divert layer, copy-then-send (use compose_divert for the function)

**Language registry entry**:
One registry entry is one record: `struct LanguageEntry` in `src/aggregator.rs` carries the
implementation (`Arc<dyn Language>`), its origin (`enum LanguageOrigin`) and its `HostRequirements`
declaration together under a single name, so the three travel as a unit. `enum EngineLanguageKind`
names the built-in provenance an `Engine` origin points at (`simple`, `jsonpath`, `xpath`, `rhai`,
`js`, `minijinja`); `LanguageEntry::registered` records a caller-registered implementation with an
`Unknown` declaration, and `LanguageEntry::engine` records an engine-installed one, also `Unknown`
until the engine vouches otherwise. Replacing the entry under a key replaces the origin and the
declaration with it, so an old claim never outlives its object; there is deliberately no parallel
metadata map, because a name alone never carries a claim (ADR-0103). `SharedLanguageRegistry` is the
shared map (`Arc<Mutex<HashMap<String, LanguageEntry>>>`) that named-extension admission reads.
_Avoid_: language map, language metadata, name-keyed declaration

**WireTap restart-reopen**:
Route restart reopens WireTap admission. `WireTapLifecycle::start` in `src/wire_tap.rs` resets `open`, replaces `cancel` with a fresh token, replaces `tracker` with a fresh `TaskTracker`, and clears `shutdown_called`. `WireTapLifecycle::shutdown` uses a per-handle `shutdown_called` latch so one handle cannot block a later handle; use one handle per route (single-handle discipline). Without the reset, copies after restart would be born cancelled. Source: `src/wire_tap.rs` (`struct WireTapService`, `struct WireTapLifecycle`, `fn start`, `fn shutdown`). Established by ADR-0064 via the composed divert.
_Avoid_: global reopen, shared latch (use per-handle latch, single-handle discipline)

## Aggregation contract (divergence from Apache Camel)

`StreamingSplitSegment` invokes the configured
`AggregationStrategy` with a `Vec<Result<Exchange, CamelError>>` — failed
fragments appear as `Err(e)` entries in the Vec, NOT as Exchanges with the
exception attached. This diverges permanently from Apache Camel, where the
aggregation strategy receives the failed Exchange and inspects
`exchange.getProperty(Exchange.EXCEPTION_CLASS)` to decide recovery.

The rust-camel model is forced by ADR-0019 (`ExceptionDisposition` enum
replaces `handled:bool`) and the Tower separation (`Service<Exchange>`
returns `Result<Exchange, CamelError>`, not Exchange-with-exception-state).
Aggregation strategies that need error-aware logic must inspect the `Result`
shape; they cannot rely on the Camel-style exception-attached Exchange.

Per ADR-0046 §Anti-patrones, this divergence is documented here as tracked
content (not in a gitignored spike doc). Source: spike Splitter (commit
`8d31e74a`), divergence label D2.

The split expression fails loud on a wrong-type body. `SplitSegment::run`
propagates `CamelError::TypeConversionFailed` before fragmentation when the
body does not match the expression's expected type. The error message names
the expression, the received body type, and the fix: add an unmarshal step before split.
This replaces the previous silent pass-through (eager built-ins returned the
original exchange and left downstream aggregation unfired) and the declarative
single-fragment fallback (the exchange was cloned as one unsplit fragment).

Genuinely empty content still returns the original exchange and skips
aggregation. `Body::Empty`, empty text, and an empty array all yield zero
fragments, so the empty-fragment branch keeps `Ok(original)`. Only a type
mismatch fails; empty content is not an error.

## Stateful repository EIPs (ADR-0046 retro-exempt)

`IdempotentConsumerSegment` (`struct IdempotentConsumerSegment` and `impl OutcomePipeline for IdempotentConsumerSegment` in `src/idempotent_consumer.rs`) and `ClaimCheckService` (`struct ClaimCheckService` in `src/claim_check.rs`) are stateful EIPs backed by a repository trait, implemented 2026-06-27/28 (before ADR-0046 was accepted 2026-07-17). They are **retroactive-exempt** from the ADR-0046 consultation protocol per §Scope: no Camel test-mining is required. This section documents their contract **from existing behaviour** (not from a Camel comparison) so a future contributor understands the shape without re-deriving it. The Idempotent Consumer reservation contract is normative in ADR-0099, as amended by ADR-0105, and diverges from Camel on purpose.

- **Idempotent Consumer** — backed by `Arc<dyn IdempotentRepository>` (`trait IdempotentRepository` in `camel-api/src/idempotent.rs`). The segment computes a message id via `MessageIdSource` (`enum MessageIdSource` in `src/idempotent_consumer.rs`), resolves the key through `OnMissingKey`, and then runs one of two paths: lazy mode checks `contains(key)` and either runs the body + records the key (first sighting) or skips the body (duplicate); eager mode claims the key before the child and resolves the claim afterwards. Maps to Camel's `IdempotentConsumer` / `MessageIdRepository`; the repository abstraction is the rust-camel analogue. The reservation contract is ADR-0099 as amended by ADR-0105:
  - **Missing-key resolution.** An absent key and an empty key are one condition. `OnMissingKey::Fail` (the default) fails the exchange with an error naming the step and the repository, and the child does not run. `OnMissingKey::Process` logs a warning and forwards the exchange to the child with no repository interaction. An empty key is never registered. The synchronous and asynchronous arms behave the same.
  - **Namespace composition.** The segment's optional `namespace` field composes `{namespace}:{key}` for every repository operation, so two steps with different namespaces never treat each other's keys as duplicates on a shared repository. `camel-dsl` validates the value at route compile and `fn validate_idempotent_namespace` in `src/idempotent_consumer.rs` is the single source of the rule; `IdempotentConsumerSegment::new` re-checks it as a fail-closed constructor backstop, so an invalid namespace never reaches the repository. Composition runs after the missing-key decision and before any repository operation. Two limitations are documented, not detected: composition is plain concatenation, so an un-namespaced key `a:x` equals key `x` under namespace `a`; and `namespace` is unrelated to `idempotent_repo.key_prefix`, so adding it to an existing step leaves the old un-prefixed keys unmatched (invisible to the step, not deleted).
  - **Eager claim and commit.** The step mints a fresh owner token and claims the key for `reservation_ttl` before the child runs; it never calls `contains` on this path. `Committed` is a duplicate skip, and `HeldBy` a live foreign token fails the delivery with the reservation-held error. A child `Completed` or `Stopped` commits. A child `Failed` with `remove_on_failure: false` also commits, keeping the explicit at-most-once contract. With the default `remove_on_failure: true`, a failed child releases instead; a failed release fails the exchange with the child error unchanged and logs the release error as a separate field. A lost lease at commit keeps the child outcome, logs at error level, and increments `camel.idempotent.commit_lost_leases`.
  - **Claim ownership and recovery (ADR-0105).** The segment keeps a process-local registry of tokens it issued. A drop guard marks a token abandoned when the delivery future is dropped; a failed release also marks it. The mark is a local flag write and performs no repository operation. A delivery that sees `HeldBy` an abandoned token calls `take_over` and runs the child once. A claim abandoned by another process or by a crash heals when its expiry elapses. `fn parse_reservation_ttl` in `src/idempotent_consumer.rs` is the single source of the `reservation_ttl` rule: absent yields 300 s, and the accepted range is 1 s..=24 h. A `Claimed` record is never read as a duplicate.
  - **Observability.** A duplicate skip sets `camel.idempotent.duplicate = true` and increments `camel.idempotent.duplicates` with the `repository` label, on a contains hit and on an eager claim that reports the key committed. A failed non-eager add after a successful child keeps the exchange successful, logs at error level, and increments `camel.idempotent.add_failures` with the `repository` label. A lost lease at commit increments `camel.idempotent.commit_lost_leases` with the `repository` label.
- **Claim Check** — backed by `Arc<dyn ClaimCheckRepository>` (`trait ClaimCheckRepository` in `camel-api/src/claim_check.rs`), driven by `ClaimCheckOp` (Set / Get / GetAndRemove / Push / Pop) and `KeyExpression` (`type KeyExpression` in `src/claim_check.rs`). Stash/retrieve of the message body against a key. Maps to Camel's Claim Check EIP operation set.

If a concrete design question about divergence from Camel emerges for either EIP, it is escalated case-by-case at that point (ADR-0046 §Scope); until then the documented contract above is sufficient. No `gap-coverage` bd or mandatory protocol is opened — these are voluntary-resolution entries (blind spot #16), not `FC-BEHAVIORAL-PARITY-GAP`.

## ADR-0012 log-policy sites

The table is the full census of `// log-policy:` markers in `crates/camel-processor/src/`
(`grep -rn "log-policy:" crates/camel-processor/src/`, 30 hits, bd `rc-zmj25`). Thirty
sites: sixteen **(a) handler-owned** — thirteen `warn!` sites because the route ErrorHandler owns
ERROR responsibility, plus three `debug!` skip sites classified by bd `rc-f62hz`; thirteen
**system-broken** sites use `error!`; one post-ack best-effort site uses `warn!` and reports a
metric under ADR-0029. The three `cache_eip.rs` skip sites are category (a) handler-owned
(`debug!` — a skip is not a failure, the handler owns the `Completed` outcome; ADR-0012 Taxonomy
row (a), bd `rc-f62hz`), with markers renamed from the retired unclassified cache-skip family.

| File | Symbol / site | Category | Annotation |
|------|---------------|----------|------------|
| `aggregator.rs` | `AggregatorService::force_complete_all` | (a) handler-owned | `// log-policy: handler-owned` — force-complete aggregation failed |
| `aggregator.rs` | `fn spawn_timeout_task` | (a) handler-owned | `// log-policy: handler-owned` — timeout aggregation failed |
| `aggregator.rs` | `fn spawn_timeout_task`, in-task panic containment | system-broken | `// log-policy: system-broken` — user aggregation strategy panicked (mission 700) |
| `aggregator.rs` | `AggregatorService::shutdown_inner`, keyed join backstop | system-broken | `// log-policy: system-broken` — timeout-task handle still registered panicked at shutdown (mission 700) |
| `wire_tap.rs` | `WireTapService::call` | (a) handler-owned | `// log-policy: handler-owned` — processing error |
| `resequencer/batch.rs` | `BatchPolicy::accept` | (a) handler-owned | `// log-policy: handler-owned` — correlation expression failed |
| `error_handler.rs` | `fn execute_on_steps` | (a) handler-owned | `// log-policy: handler-owned` — on-steps pipeline failed |
| `multicast_segment.rs` | `sequential_multicast` partial-success discard | (a) handler-owned | `// log-policy: handler-owned` — partial success discards failed branch outcomes |
| `multicast_segment.rs` | `parallel_multicast` partial-success discard | (a) handler-owned | `// log-policy: handler-owned` — partial success discards failed branch outcomes |
| `resequencer/mod.rs` | `ResequencerService::with_config` post-driver task | post-ack best-effort | `// log-policy: post-ack failure (ADR-0012 best-effort, ADR-0029 I7)` — continuation call failed |
| `resequencer/mod.rs` | post-driver task, continuation panic containment | system-broken | `// log-policy: system-broken` — user continuation panicked; flush drain continues (mission 700) |
| `resequencer/mod.rs` | `ResequencerService::shutdown`, driver join backstop | system-broken | `// log-policy: system-broken` — post-driver task panicked during shutdown flush (mission 700) |
| `resequencer/mod.rs` | `ResequencerService::shutdown`, actor join | system-broken | `// log-policy: system-broken` — actor task panicked during shutdown (mission 700) |
| `error_handler.rs` | `fn send_to_handler`, no producer | system-broken | `// log-policy: system-broken` — Exchange failed; the configured error handler has no delegate for this error |
| `error_handler.rs` | `fn send_to_handler`, producer not ready | system-broken | `// log-policy: system-broken` — DLC/handler not ready |
| `error_handler.rs` | `fn send_to_handler`, producer call failed | system-broken | `// log-policy: system-broken` — DLC/handler call failed |
| `cache_eip.rs` | `fn write_back`, capacity-full skip | (a) handler-owned | `// log-policy: handler-owned` — cache at capacity, skipping write-back |
| `cache_eip.rs` | `fn write_back`, oversized skip | (a) handler-owned | `// log-policy: handler-owned` — body exceeds `max_entry_bytes`, write-back skipped |
| `cache_eip.rs` | `CacheService::run_miss`, capacity-full skip (stream write-back) | (a) handler-owned | `// log-policy: handler-owned` — cache at capacity, skipping write-back for stream |
| `idempotent_consumer.rs` | `IdempotentConsumerSegment::commit_claim`, commit reports `LostLease` | system-broken | `// log-policy: system-broken` — repository commit lost the lease; the child outcome is kept |
| `idempotent_consumer.rs` | `IdempotentConsumerSegment::commit_claim`, unsupported commit outcome | system-broken | `// log-policy: system-broken` — repository commit returned an unsupported outcome |
| `idempotent_consumer.rs` | `IdempotentConsumerSegment::commit_claim`, commit call failed | system-broken | `// log-policy: system-broken` — repository commit failed; the claim heals at expiry |
| `idempotent_consumer.rs` | `IdempotentConsumerSegment::run`, add failed post-success | system-broken | `// log-policy: system-broken` — repository add failed post-success; next delivery may re-process |
| `idempotent_consumer.rs` | `IdempotentConsumerSegment::run`, release failed on failure rollback | system-broken | `// log-policy: system-broken` — repository release failed on failure rollback; the claim is marked abandoned |
| `resequencer/batch.rs` | `BatchPolicy::accept`, bucket cap reached | (a) handler-owned | `// log-policy: handler-owned` — bucket cap reached, dropping exchange |
| `resequencer/batch.rs` | `BatchPolicy::accept`, per-bucket cap reached | (a) handler-owned | `// log-policy: handler-owned` — per-bucket cap reached, dropping exchange |
| `resequencer/batch.rs` | `BatchPolicy::accept`, timeout-task cap reached | (a) handler-owned | `// log-policy: handler-owned` — timeout-task cap reached; bucket relies on size/flush completion |
| `wire_tap.rs` | `fn run_tap`, endpoint poll_ready failed | (a) handler-owned | `// log-policy: handler-owned` — WireTap endpoint poll_ready failed |
| `resequencer/stream.rs` | `StreamPolicy::insert_bounded`, zero-capacity drop | (a) handler-owned | `// log-policy: handler-owned` — capacity is zero, dropping incoming exchange |
| `resequencer/stream.rs` | `StreamPolicy::insert_bounded`, capacity exceeded | (a) handler-owned | `// log-policy: handler-owned` — capacity exceeded, dropping incoming exchange |

The `log` step (`LogProcessor`, `DynamicLog` in `log.rs`) is **not** an annotated site. It is a
user-output mechanism: the route author selects the level, so `level: error` emits `error!`
(bd rc-kuxdm). The `lint-log-levels` exclusion is symbol-bound (`STRUCTURAL_EXCLUSIONS` in
`scripts/xtask/src/main.rs`), the same way as `camel-log` `LogProducer`.

## Metrics

Metrics instrumentation is wired where ADR-0066 families demand it:
circuit_breaker (rejections + state transitions), aggregator and resequencer
(queue depth on their maintenance/sampling passes — the TTL sweep also runs
metrics-only when bucket_ttl is unset). Remaining processors have no
family obligation; broader instrumentation stays tracked as TODO(PROC-004)
in `camel-processor/src/log.rs`.

## Aggregator EIP divergences from Apache Camel (ADR-0046 protocol)

This section records divergences surfaced by applying the ADR-0046 protocol to the Aggregator EIP;
each divergence names the forcing contract shape or ADR and the observable consequence. The
Splitter-specific divergence D2 lives in the separate "Aggregation contract (divergence from Apache
Camel)" block above.

### D-A1: binary-fold strategy contract — no null oldExchange on first message

Apache Camel's `AggregationStrategy.aggregate(Exchange oldExchange, Exchange newExchange)` receives
`null` for `oldExchange` on the FIRST message of a bucket, letting a strategy initialize.
rust-camel's `AggregationFn = Arc<dyn Fn(Exchange, Exchange) -> Exchange + Send + Sync>` (defined in
`crates/camel-api/src/aggregator.rs`, the `AggregationFn` alias) ALWAYS receives two exchanges: the first message sits
untouched in the bucket, and the strategy is first invoked as `f(ex1, ex2)` when the second
message arrives. Forcing contract shape: the binary `AggregationFn` signature + the bucket model
that retains the first exchange as the fold seed. Observable consequence: a strategy needing
initialize-on-first logic must branch on a sentinel in the accumulated body (or check a property)
rather than on a null oldExchange. Pinned by `aggregator::tests::test_da1_strategy_receives_two_exchanges_first_message_preserved`.

### D-A2: AggregationFn cannot signal failure — no Result return

Apache Camel's `AggregationStrategy.aggregate()` may throw, propagating the exception and failing the
aggregated exchange. rust-camel's `AggregationFn` returns `Exchange` (not
`Result<Exchange, CamelError>`), so a custom strategy has no path to signal invalid aggregation
through the return type except by panicking. Forcing contract shape: the `AggregationFn` alias at
`crates/camel-api/src/aggregator.rs` — `Arc<dyn Fn(Exchange, Exchange) -> Exchange + Send + Sync>`.
This is the D2-family divergence for the Aggregate EIP specifically — distinct from the Splitter
EIP's `Vec<Result<Exchange, CamelError>>` shape documented in the "Aggregation contract" block
above. Observable consequence: error-aware aggregation logic cannot be expressed in the strategy
return; it must live outside (e.g. in a downstream doTry/error-handler per ADR-0019) or in a
wrapping service.

### D-A3: force-completion-on-stop channel-mediated emission + drop under pressure

Apache Camel's `forceCompletionOnStop()` flows pending buckets synchronously through the downstream
pipeline during `context.stop()`. rust-camel's `force_complete_all()` (in
`crates/camel-processor/src/aggregator.rs`, the `force_complete_all` method) is nonblocking
(`-> ()`): it cannot return completed exchanges inline, so it emits them through a bounded `late_tx`
mpsc channel of `AggregateEmission { exchange, claims }` items (capacity 256, see
`crates/camel-core/src/lifecycle/adapters/route_controller.rs` where the channel is created) that a
`select!` arm drains into the post-pipeline. Each emission carries the stashed exchanges'
`InFlightClaim`s (attached via `AggregatorService::submit_with_claim`, which returns an
`AggregationReceipt`); the drain arm must hold them across the post-pipeline — the claim-stash
contract keeps `CamelContext::total_in_flight()` exact while a bucket is pending. Boolean semantics
are
equal: `force_completion_on_stop == true` emits pending buckets, `== false` drops them. Two
divergences: (1) channel-mediated async emission vs Camel's synchronous flow; (2) under
late-channel-full pressure, `try_send` fails and the force-completed exchange is DROPPED with a
`warn!` log (the "aggregator force-complete emit dropped" warn site in `force_complete_all`) — Camel
has no equivalent drop path. Forcing contract shape: nonblocking `force_complete_all() -> ()`
(the nonblocking signature is forced by the Tower `Service` shutdown lifecycle — shutdown cannot
block on inline return) plus the bounded `late_tx` (capacity 256) that the route controller's
`select!` arm drains. Pinned by
`aggregator::tests::test_da3_force_complete_all_drops_on_saturated_channel`.

### D-A4: per-bucket timeout task vs central completion-timeout-checker + knob divergence

Apache Camel runs a single background `completionTimeoutChecker` thread that polls all
buckets every `completionTimeoutCheckerInterval(ms)` to find expired ones. rust-camel
uses a per-bucket dedicated tokio task spawned by `spawn_timeout_task` (in
`crates/camel-processor/src/aggregator.rs`, the `spawn_timeout_task` function), cancelled
and reset on each new exchange for that key, PLUS a `bucket_ttl` background sweep
(interval `ttl/2`, floor 50ms) as a fallback eviction path, PLUS a `max_timeout_tasks`
DoS cap that gracefully degrades to TTL-only eviction when the cap is reached. The
observable completion semantics are EQUAL (a bucket completes after the configured
inactivity period) but the MECHANISM differs.

Knob divergence: rust-camel exposes `max_timeout_tasks` and `bucket_ttl` (Camel does not);
Camel exposes `completionTimeoutCheckerInterval` (rust-camel does not — the per-bucket task
makes it unnecessary). Forcing contract shape: `CompletionCondition::Timeout` (in
`crates/camel-api/src/aggregator.rs`), `AggregatorConfig.max_timeout_tasks`, and
`AggregatorConfig.bucket_ttl` (same file) — all three configuration contracts already defined
in `AggregatorConfig`. Pinned by
`aggregator::tests::test_timeout_completes_bucket`,
`aggregator::tests::test_timeout_resets_on_new_exchange`,
`aggregator::tests::test_bucket_ttl_eviction`, and
`aggregator::tests::test_aggregator_timeout_task_cap_no_panic_under_flood`.

### D-A5: mandatory memory bounds — validate() rejects unbounded configs

Apache Camel's default in-memory aggregation repository is UNBOUNDED (no mandatory cap; the operator
may configure one). rust-camel's `AggregatorConfig::validate()` (the `validate` method in
`crates/camel-api/src/aggregator.rs`) REJECTS any config with no memory-release bound — it returns
`CamelError::ConfigValidation(ConfigValidationError::AggregatorMissingMemoryBound)` when none of
`max_buckets`, a `Timeout` completion condition, or `bucket_ttl` is set, and
`ConfigValidationError::AggregatorTimeoutRequiresTtl` when a `Timeout` completion is present without
`bucket_ttl`. The builder defaults are `max_buckets = 10_000` and `bucket_ttl = 300s`. Forcing ADR:
ADR-0033 (security defaults — typed `ConfigValidationError`, operators may match on the variant).
Consequence for an operator migrating from Camel: a config that is valid (if risky) in Camel may be
REJECTED at build/validate time here; the operator must set an explicit bound. Pinned by
`camel_api::aggregator::tests::test_aggregator_config_rejects_no_memory_bound` (substring check) and
`camel_api::aggregator::tests::test_da5_validate_returns_typed_missing_memory_bound_variant` (typed-variant pin).

### G-A1 (gap-coverage): completionSize as Expression — static Size only

Apache Camel supports `completionSize(expression)` where the size limit is evaluated per-exchange
(e.g. derived from a header on each incoming message). rust-camel's
`CompletionCondition::Size(usize)` (in `crates/camel-api/src/aggregator.rs`) is STATIC — the limit
is a fixed `usize` set at config time with no per-exchange evaluation path. This is a COVERAGE GAP
(less surface), NOT a forced divergence: no ADR forbids an expression-based size; it is simply not
yet implemented. Implementing it is out of scope for this change (which is documentation-only per
ADR-0046). A future feature task may add a `CompletionCondition::SizeExpr { expr, language }`
variant mirroring the existing `PredicateExpr` variant (same enum, same file).

## WireTap EIP divergences from Apache Camel (ADR-0046 protocol)

This section records divergences surfaced by applying the ADR-0046 protocol to the WireTap EIP.
Each divergence names the forcing contract shape or ADR and the observable consequence.

### D-W1: flat-semaphore admission collapse

Apache Camel uses a two-tier admission model: `maxPoolSize=20` (thread pool cap) plus
`maxQueueSize=1000` (backlog queue depth). rust-camel collapses both tiers into a single flat
concurrency cap backed by a `tokio::sync::Semaphore` with `CallerRuns` at the bound.
Forcing rationale: Camel's own virtual-thread executor is documented as exactly this
semaphore-based flat cap. Observable consequence: operators configure one bound
(`max_concurrent`), not pool size plus queue depth.

### D-W2: CallerRuns transient exceed

Under saturation the inline task makes total concurrent execution reach `bound + 1` transiently.
Forcing rationale: `CallerRuns` runs the tap on the caller's thread rather than queueing it.
Observable consequence: peak concurrency is `bound + number_of_saturated_callers`, not exactly
`bound`.

### D-W3: route-level teardown, not CamelContext-level

WireTap taps are drained or aborted at route `shutdown` (ADR-0022 `StepLifecycle`), not at
CamelContext shutdown. Forcing rationale: rust-camel has no global `CamelContext` shutdown hook;
the route lifecycle owns the drain. Observable consequence: stopping a route drains its taps;
there is no cross-route pool.

### D-W4: absent pool-profile knobs

Apache Camel exposes `poolSize`, `maxPoolSize`, `maxQueueSize`, `rejectedPolicy`, and executor
service references. rust-camel exposes only `max_concurrent` and `shutdown_grace`.
Forcing rationale: the flat-semaphore model (D-W1) makes the pool and queue knobs redundant.
Observable consequence: operators cannot tune the queue depth or choose a rejection policy
other than `CallerRuns`.
