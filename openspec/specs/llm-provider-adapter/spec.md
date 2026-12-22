# llm-provider-adapter Specification

## Purpose
TBD - created by archiving change llm-genai-adapter. Update Purpose after archive.
## Requirements
### Requirement: Provider adapter SDK isolation behind the ADR-0020 boundary

The LLM component SHALL confine production genai SDK imports to `provider/genai_adapter.rs`. The factory SHALL dispatch adapter constructors without importing the SDK. Configuration SHALL use crate-owned service selectors, not SDK types. `LlmProvider` and Camel request/response types SHALL remain unchanged. Configuration, factory, error documentation/tests, and feature gates MAY change to support additional providers while preserving existing OpenAI, Ollama, and Mock behavior. Producer, producer-cache, cost, and mock behavior SHALL remain unchanged.

#### Scenario: boundary test enforces the genai allowlist

- **GIVEN** `tests/boundary.rs` scanning all `.rs` files of the crate for the
  patterns `genai::` and `use genai` (word-boundary matched so `genai_adapter`
  path segments and identifiers do not themselves match) with its allowlist —
  `provider/genai_adapter.rs` and `provider/genai_adapter_tests.rs` ONLY
  (`provider_factory.rs` is NOT on the allowlist)
- **WHEN** a deliberate temporary `use genai::` import is added to a
  non-allowlisted file
- **THEN** the boundary test fails, and passes again after the violation is
  reverted

#### Scenario: untouched surfaces pass unchanged

- **GIVEN** the change added generic providers through configuration, factory dispatch, feature gates and docs
- **WHEN** the full crate test suite runs (`cargo test -p camel-component-llm --all-features`)
- **THEN** every pre-existing test outside the adapter/boundary files passes without modification, including all `producer_*_tests.rs` and `tests/*` except `boundary.rs`

#### Scenario: boundary scanner covers generic providers

- **GIVEN** generic providers implemented behind the adapter
- **WHEN** `tests/boundary.rs` scans the crate
- **THEN** only `provider/genai_adapter.rs` and `provider/genai_adapter_tests.rs` contain permitted SDK imports
- **AND** all existing provider and producer tests continue to pass

### Requirement: Chat stream maps genai events to Camel events with usage

The adapter SHALL set `capture_usage = true` on every chat stream request and
SHALL map `ChatStreamEvent::Chunk` text to `ChatEvent::Delta`, then any
complete tool calls (see the tool-call requirement), then terminate with one
`ChatEvent::Finished`. The stream event order SHALL be `Delta*` → `ToolCall*` →
`Finished`. `Finished` SHALL carry the observed `LlmUsage`, the mapped
`FinishReason`, and `model = Some(<resolved requested model>)` (recorded loss:
genai does not report the serving model). Reasoning chunks (`reasoning_content`)
SHALL be dropped (matching current behaviour). Usage derivation for chat SHALL
be: `None` when the prompt or completion token count is missing; otherwise
`total_tokens = total_tokens.unwrap_or(prompt + completion)`; negative counts
are treated as missing.

#### Scenario: OpenAI SSE deltas, usage and finish reason

- **GIVEN** a wiremock OpenAI-compatible server returning a canned SSE stream
  containing a `reasoning_content` chunk, text chunks, and a usage-carrying
  final chunk with `finish_reason`
- **WHEN** `chat_stream` consumes the stream
- **THEN** the reasoning chunk produces NO `Delta`, the text chunks produce
  `Delta` events in order, and the stream ends with exactly one `Finished`
  with usage, the mapped finish reason, and the requested model
- **AND** the captured request body contains
  `stream_options.include_usage=true`

#### Scenario: missing usage field yields no usage

- **GIVEN** a wiremock stream whose final chunk omits the completion token
  count
- **WHEN** `chat_stream` consumes the stream
- **THEN** `Finished.usage` is `None` (all-or-nothing per the derivation rule)

### Requirement: Tool calls are emitted exactly once per tool-call id, complete, at stream end

The adapter SHALL enable `capture_tool_calls` and SHALL emit one complete
`ChatEvent::ToolCall` per tool-call id (full arguments JSON) at stream end,
preserving today's per-id buffering so parallel tool calls in one turn each
produce their own event. It SHALL NOT emit on `ChatStreamEvent::ToolCallChunk`
(which carries partial argument deltas). Recorded genai limitation: the genai
OpenAI streamer reads only the FIRST tool call of each delta
(`delta_tool_calls.first()`); several tool calls packed into a single delta
would lose all but the first with no error signal — the adapter SHALL pin this
behaviour with a test so a future genai upgrade surfaces the change.

#### Scenario: chunked tool-call arguments collapse to one complete call

- **GIVEN** a wiremock OpenAI-compatible server streaming one tool call's
  arguments across multiple deltas
- **WHEN** `chat_stream` consumes the stream
- **THEN** exactly one `ToolCall` event is emitted for that id carrying the
  complete arguments JSON and the tool name

#### Scenario: two parallel tool calls produce two events

- **GIVEN** a wiremock OpenAI-compatible server streaming two distinct
  tool-call ids, each with chunked arguments
- **WHEN** `chat_stream` consumes the stream
- **THEN** two `ToolCall` events are emitted, one per id, each with complete
  arguments, before the single `Finished`

#### Scenario: multiple calls inside one delta pin the genai limitation

- **GIVEN** a wiremock server packing two tool calls into a single streaming
  delta
- **WHEN** `chat_stream` consumes the stream
- **THEN** only the first tool call is emitted (genai reads
  `delta_tool_calls.first()`) — the test documents and pins this known
  limitation

### Requirement: Embeddings return vectors in request order with usage

The adapter SHALL map genai embed responses so that output vector index order
matches the request input order, for both OpenAI and Ollama. The embed request
SHALL carry the per-request model, defaulting to the provider's
`default_model` (guarding Ollama's 501 on missing model). Embed usage SHALL be
derived as `completion_tokens = 0`, `total_tokens =
total_tokens.unwrap_or(prompt_tokens)`, with negative values treated as
missing. `EmbedResponse.metadata` SHALL be empty (recorded loss).

#### Scenario: OpenAI and Ollama embed vectors and usage

- **GIVEN** wiremock servers for `/v1/embeddings` (OpenAI) and `/api/embed`
  (Ollama) returning embeddings in a known order plus token counts
- **WHEN** `embed` is called with multiple inputs in a known index order
- **THEN** vectors are returned in the request index order with usage derived
  per the embed rule for both providers

#### Scenario: embed request body carries the model

- **GIVEN** an adapter configured with `default_model = "embeddinggemma"` and a
  request without an explicit model
- **WHEN** `embed` builds the genai request
- **THEN** the captured request body's `model` field is `embeddinggemma`

### Requirement: Provider errors map to the LlmError taxonomy with correct retryability

The adapter SHALL map genai errors onto the project `LlmError` taxonomy. On the
STREAM path it SHALL downcast the boxed `Error::WebStream { error }` to
`HttpError` (status/body) and to `reqwest::Error` (`is_timeout`/`is_connect`)
before mapping; an unmappable stream error falls to `LlmError::provider(..)`.
Mapping: 401 and 403 → `AuthFailed`; 404 for a missing model → `ModelNotFound`;
400 and 422 → `InvalidRequest`; 5xx → `ProviderUnavailable`; `StreamParse` →
`Protocol`; connect errors → `Network`. A 429 SHALL be disambiguated by body —
quota detection matches `error.code == "insufficient_quota"` or
`error.type == "insufficient_quota"` → `QuotaExceeded` (NOT retryable); any
other 429 → `RateLimit` (retryable). On the stream path genai drops response
headers, so chat-stream 429 maps to `RateLimit { retry_after: None }` (same as
today). On the embed path the `Retry-After` header from
`ResponseFailedStatus.headers` SHALL be honoured when it is a delta-seconds
value; an HTTP-date `Retry-After` maps to `retry_after: None`. A mid-stream
error SHALL surface as a mapped `Err` item and SHALL NOT be followed by a
`Finished` event. Timeout errors SHALL name the layer that fired: a connect
timeout → `TransportTimeout { phase: Connect, after: connect bound }`
(retryable); a read-idle lapse → `TransportTimeout { phase: Idle, after:
read-idle bound }` (retryable); the producer deadline lapse →
`Timeout(deadline)` (retryable). Every timeout display SHALL contain the word
`timeout` and the duration that fired. On the decision path a transport
timeout inside a per-request total maps to `Timeout(request_total)` unchanged,
and a connect timeout maps to `TransportTimeout { Connect }`. The transport
SHALL NOT report a configured duration it did not enforce. In materialized
mode with `network_retry` enabled, a transport timeout inside one chat attempt
SHALL be retried only while the manual-loop conditions hold — the retry policy
permits another attempt, the configured deadline has not lapsed, and no
non-empty content Delta has arrived; once a content Delta has arrived the loop
SHALL NOT retry. With `network_retry` disabled, or in streaming mode, there is
no retry.

In the manual retry loop (`run_with_retry`), a `RateLimit.retry_after` greater
than the sleep cap SHALL NOT be slept as-is. With no total deadline configured
the cap is `network_retry.max_delay`; with a total deadline configured the cap
is the minimum of `network_retry.max_delay` and the remaining budget. The
loop SHALL evaluate, in order: a spent budget (`remaining` zero, including a
sleep that just ended at the deadline) SHALL return `Timeout(total)` without
launching another attempt; a zero cap with a positive header SHALL return
`RetryAfterCapped` immediately (no sleep, no further attempt, so an
unlimited-retry configuration cannot busy-spin on a truncated wait); a header
at or under the cap (equality included, `Retry-After: 0` under a zero cap
included) SHALL be slept as-is (`Duration::ZERO` sleeps nothing) and SHALL
NOT be annotated; a header above a positive cap SHALL make the loop log a
warning naming both durations, sleep the cap, and carry
`RetryAfterCapped { requested, capped_to }` — a retryable variant whose
display names both durations, where `capped_to` is the calculated bound and
not proof of a completed sleep — as the error exhaustion surfaces. The
normalization SHALL apply to an eligible rate-limit failure at every
post-policy return point, so a final over-cap `RateLimit` on the exhaustion
return is surfaced as `RetryAfterCapped`, and a later success or a different
failure SHALL NOT be replaced by a stale capped error. When the computed cap
is zero because the budget is spent, the loop SHALL return `Timeout(total)`
without launching another attempt (the sleep ending exactly at the deadline
launches no further request). N attempts SHALL produce at most N−1 sleeps.
`RetryAfterCapped` SHALL be added to the retryable set; a capped rate limit
stays retryable after the cap. A rate limit without `Retry-After` SHALL keep
the exponential backoff sequence unchanged (`delay_for`, clamped to
`max_delay`, jitter included); exponential backoff delays SHALL NOT be
re-capped by the remaining budget — the outer `apply_timeout` deadline
continues to cut those sleeps short. The raw-error returns for a disabled or
absent policy, for streaming mode, and for content-started requests SHALL be
unchanged.

#### Scenario: chat stream 429 is retryable without retry-after

- **GIVEN** a wiremock chat endpoint answering 429 with a rate-limit (non-quota)
  body
- **WHEN** `chat_stream` consumes the stream
- **THEN** the stream errors with `LlmError::RateLimit { retry_after: None }`
  and `is_retryable` is true

#### Scenario: embed 429 honours delta-seconds Retry-After

- **GIVEN** a wiremock embed endpoint answering 429 with header
  `Retry-After: 7` and a rate-limit body
- **WHEN** `embed` is called
- **THEN** the error is `LlmError::RateLimit { retry_after: Some(Duration::from_secs(7)) }`

#### Scenario: embed 429 with HTTP-date Retry-After maps to None

- **GIVEN** a wiremock embed endpoint answering 429 with an HTTP-date
  `Retry-After` header
- **WHEN** `embed` is called
- **THEN** the error is `LlmError::RateLimit { retry_after: None }`

#### Scenario: 429 insufficient_quota is not retryable

- **GIVEN** a wiremock endpoint answering 429 with a body whose `error.code` or
  `error.type` is `insufficient_quota`
- **WHEN** the error is mapped (either operation)
- **THEN** the result is `LlmError::QuotaExceeded` and `is_retryable` is false

#### Scenario: 401 auth and 503 unavailable

- **GIVEN** wiremock endpoints answering 401 and 503 respectively
- **WHEN** the errors are mapped
- **THEN** 401 yields `AuthFailed` and 503 yields `ProviderUnavailable`
  (retryable per `error.rs`)

#### Scenario: connection refused maps to Network

- **GIVEN** a chat endpoint that refuses connections
- **WHEN** `chat_stream` runs against it
- **THEN** the error maps to `Network` (retryable)

#### Scenario: connection refused and timeout on chat stream

- **GIVEN** a chat endpoint that refuses connections, and a configured timeout
  exceeded against a stalled wiremock endpoint
- **WHEN** `chat_stream` runs against each
- **THEN** connection refused maps to `Network` (retryable) and timeout maps to
  `Timeout` carrying the configured duration (retryable)

#### Scenario: connect timeout names the connect layer

- **GIVEN** a chat endpoint that accepts no TCP connection within the connect
  bound
- **WHEN** the connection attempt lapses
- **THEN** the error is `TransportTimeout { phase: Connect, .. }` (retryable)
  whose display contains `timeout` and the connect bound

#### Scenario: read-idle lapse names the idle layer

- **GIVEN** a chat endpoint that sends headers and then stalls, with a test
  read-idle bound
- **WHEN** the idle bound lapses before the producer deadline
- **THEN** the error is `TransportTimeout { phase: Idle, .. }` (retryable)
  whose display contains `timeout` and the idle bound

#### Scenario: producer deadline keeps Timeout with the configured duration

- **GIVEN** a stalled chat endpoint with `timeout_secs = D` smaller than the
  read-idle bound
- **WHEN** the producer deadline lapses
- **THEN** the error is `Timeout(D)` whose display contains `timeout` and `D`

#### Scenario: read-idle guard is a per-read inactivity bound, not a total

- **GIVEN** a chat endpoint streaming one chunk every 100 ms for 1.2 s under a
  300 ms test read-idle bound
- **WHEN** the stream is consumed
- **THEN** it completes with the full text — the idle timer resets on every
  read

#### Scenario: Transport timeout before content is retried

- **GIVEN** materialized mode, `network_retry` with `max_attempts = 2`, and a
  staged endpoint whose first attempt stalls before any content Delta (the
  read-idle guard fires) and whose second attempt answers normally
- **WHEN** the producer runs
- **THEN** it succeeds and the server recorded 2 requests

#### Scenario: Transport timeout after content is not retried

- **GIVEN** materialized mode with `network_retry` enabled, and a staged
  endpoint whose first attempt streams a non-empty content Delta and then
  stalls
- **WHEN** the producer runs
- **THEN** it fails with the mapped transport timeout and the server recorded
  1 request

#### Scenario: Retry-After beyond the cap sleeps the cap and names both values

- **GIVEN** a materialized producer with `network_retry` jitter-free,
  `max_attempts = 3`, `max_delay_ms = 60000`, no deadline, and a provider that
  answers 429 with `Retry-After: 86400` on every attempt (virtual time)
- **WHEN** the retry loop exhausts the attempts (3 attempts, 2 sleeps)
- **THEN** the loop sleeps 60 s (the cap) per retry, never 86400 s, and the
  surfaced error is `RetryAfterCapped { requested: 86400s, capped_to: 60s }`
  whose display names both `86400s` and `60s`, and `is_retryable` is true

#### Scenario: Retry-After under the cap is honoured unchanged

- **GIVEN** a materialized producer with `network_retry` jitter-free,
  `max_attempts = 3`, `max_delay_ms = 60000`, and a provider that answers 429
  with `Retry-After: 3` on every attempt (virtual time)
- **WHEN** the retry loop exhausts the attempts (3 attempts, 2 sleeps)
- **THEN** the loop sleeps 3 s per retry and the surfaced error is the original
  `RateLimit { retry_after: Some(3s) }`, not `RetryAfterCapped`

#### Scenario: Retry-After equal to the cap is honoured, not annotated

- **GIVEN** a materialized producer with `network_retry.max_delay_ms = 3000`,
  no deadline, and a provider that answers 429 with `Retry-After: 3` on every
  attempt (virtual time)
- **WHEN** the retry loop exhausts the attempts
- **THEN** the loop sleeps 3 s per retry and the surfaced error is the original
  `RateLimit`, not `RetryAfterCapped`

#### Scenario: Rate limit without Retry-After keeps exponential backoff

- **GIVEN** a materialized producer with `network_retry` jitter-free
  (`initial_delay_ms = 100`, `multiplier = 2.0`, `max_delay_ms = 60000`,
  `max_attempts = 3`), no deadline, and a provider that answers one 429 with
  no `Retry-After` header and then succeeds
- **WHEN** the retry loop runs
- **THEN** the first retry sleeps 100 ms and the second would sleep 200 ms —
  the exponential sequence unchanged — and the call succeeds on the retry with
  no `RetryAfterCapped` error

#### Scenario: Retry-After sleep cannot extend past the total deadline

- **GIVEN** a materialized producer with `timeout_secs = 10`,
  `network_retry.max_delay_ms = 60000`, and a provider that answers 429 with
  `Retry-After: 86400` on every attempt (virtual time)
- **WHEN** the retry loop computes the delay with about 10 s of budget left
- **THEN** the sleep is capped at the remaining budget and, the budget spent,
  the call ends deterministically with `Timeout(10s)` — no further request is
  launched after a sleep that ends at the deadline

#### Scenario: Zero max_delay sleeps nothing and does not busy-spin

- **GIVEN** a materialized producer with `network_retry.max_delay_ms = 0` and
  `max_attempts = 0` (unlimited), no deadline, and a provider that answers 429
  with `Retry-After: 86400`
- **WHEN** the retry loop processes the first failure
- **THEN** the loop returns `RetryAfterCapped { requested: 86400s,
  capped_to: 0s }` immediately — no sleep, no second attempt, no spin

#### Scenario: Zero Retry-After under a zero cap keeps the raw error

- **GIVEN** a materialized producer with `network_retry.max_delay_ms = 0` and
  `max_attempts = 2`, no deadline, and a provider that answers 429 with
  `Retry-After: 0` on every attempt
- **WHEN** the retry loop exhausts the attempts (2 attempts, 1 zero-length
  sleep)
- **THEN** the surfaced error is the original `RateLimit { retry_after:
  Some(0s) }`, not `RetryAfterCapped`

#### Scenario: Embed path applies the same cap

- **GIVEN** an embed producer with `network_retry.max_delay_ms = 60000`, no
  deadline, and a wiremock embed endpoint answering 429 with
  `Retry-After: 86400` on every attempt (virtual time)
- **WHEN** the embed retry loop exhausts the attempts
- **THEN** the surfaced error is `RetryAfterCapped` naming `86400s` and the
  cap, not the raw `RateLimit`

#### Scenario: Decide path applies the same cap

- **GIVEN** a decision provider with `network_retry.max_delay_ms = 60000`,
  `timeout_secs = 300`, `max_attempts = 3`, and a wiremock decision endpoint
  answering 429 with `Retry-After: 86400` on every attempt (virtual time)
  (`decisions` feature)
- **WHEN** the decide retry loop exhausts the attempts (3 attempts, 2 capped
  sleeps of 60 s each, inside the 300 s budget)
- **THEN** the surfaced error is `RetryAfterCapped` naming `86400s` and `60s`,
  not the raw `RateLimit`

### Requirement: SSRF hardening and lazy build-once are preserved

The adapter SHALL keep URL validation and DNS pinning
(`validate_llm_url`/`validate_llm_url_pinned`) and SHALL inject the hardened
reqwest client into genai (`with_reqwest`). The underlying client SHALL be
built lazily exactly once via the existing `OnceCell` pattern, with concurrent
calls sharing the cached client.

#### Scenario: SSRF tests ported green

- **GIVEN** the ported SSRF tests (blocked metadata address, scheme checks,
  AllowInternal policy rules)
- **WHEN** the adapter test suite runs
- **THEN** all ported SSRF tests pass with identical semantics

#### Scenario: client built once under concurrency

- **GIVEN** a `BuildOverride` seam returning a genai `Client` aimed at a
  wiremock endpoint and N concurrent first calls
- **WHEN** the calls race on the uninitialized `OnceCell`
- **THEN** the client build count is exactly 1 and all calls share the cached
  client

### Requirement: Explicit provider targeting without model-name guessing

The adapter SHALL construct explicit ServiceTargets from the configured service, endpoint, credential, and model. OpenAI, Ollama, Anthropic, and Gemini SHALL map to their corresponding SDK adapter kinds. The adapter SHALL NOT infer the service from model names. Request-level model selection SHALL override the configured default without changing the selected service.

#### Scenario: unfamiliar model remains on the configured service

- **GIVEN** a generic Anthropic provider and an explicitly overridden model name that resembles another provider's model
- **WHEN** the request is built
- **THEN** the request still targets the Anthropic protocol and configured endpoint with the exact requested model

#### Scenario: OpenAI model targeting remains unchanged

- **GIVEN** an OpenAI provider configured with model `qwen3.5:4b`
- **WHEN** chat or embed builds a request
- **THEN** the request targets OpenAI, never an inferred Ollama adapter

#### Scenario: Ollama model name does not leak into OpenAI targeting

- **GIVEN** an OpenAI-feature adapter configured with model `qwen3.5:4b`
- **WHEN** a chat or embed request is built
- **THEN** the genai target is `AdapterKind::OpenAI` at the configured endpoint,
  never an inferred adapter kind

### Requirement: SDK swap recorded in docs and ADR-0020 amendment

The documentation surface SHALL stay consistent with the swap: crate
`CONTEXT.md` renames the `SiumaiProvider` term to the genai adapter,
`CONTEXT-MAP.md` updates the ADR-0020 summary line, the crate README provider
table reflects genai, ADR-0020 receives an amendment recording that the
boundary decision stands while the SDK changes to `genai =0.6.5` and that the
boundary allowlist is narrowed to the adapter + adapter tests (factory removed
as a no-import file), and `.github/workflows/integration-ollama-smoke.yml`
comment references update. (`docs/GLOSSARY.md` does not exist in the
repository; no glossary change is possible or required.)

#### Scenario: no stale siumai references in live docs

- **GIVEN** the docs surface above after the swap
- **WHEN** a case-insensitive search for `siumai` runs over those files
- **THEN** only intentional historical references remain (ADR-0020 body and its
  amendment's description of the superseded state)

### Requirement: Generic provider configuration is explicit and backward compatible

The component SHALL accept `type = "generic"` entries with `service = "anthropic"` or `service = "gemini"`, required `api_key` and `default_model`, optional `base_url`, and the existing provider timeout, concurrency, retry, pricing, and cache fields. Missing required strings SHALL fail deserialization; blank credentials or models SHALL fail validation/construction. Unknown service names SHALL fail deserialization with a diagnostic naming the rejected service and supported choices. Existing `openai`, `ollama`, and `mock` configurations SHALL retain their syntax, defaults, and behavior. Generic credentials SHALL be explicit, SHALL NOT trigger ambient SDK credential discovery, and SHALL NOT appear in Debug output or component-generated configuration diagnostics. Component-generated URL diagnostics SHALL use ADR-0051 redaction; provider response-body handling retains the existing error-mapping behavior.

#### Scenario: native protocols parse through one shape

- **GIVEN** generic Anthropic and Gemini entries with nonblank keys and default models
- **WHEN** global configuration is deserialized and validated
- **THEN** both entries retain their service, model, and shared settings

#### Scenario: misspelled service fails early

- **GIVEN** a generic entry with `service = "anthropci"`
- **WHEN** configuration is deserialized
- **THEN** parsing fails with `anthropci`, `anthropic`, and `gemini` in the diagnostic before any network call

#### Scenario: empty credential is not replaced from the environment

- **GIVEN** a generic configuration with a blank API key or blank default model
- **WHEN** validation or provider construction runs
- **THEN** configuration fails without SDK initialization, network access, or secret disclosure

#### Scenario: legacy configurations still build

- **GIVEN** unchanged OpenAI, Ollama, and Mock fixtures with their required features enabled
- **WHEN** the provider factory constructs them
- **THEN** construction succeeds with the same provider identifiers and capability behavior

### Requirement: Generic provider availability is feature controlled

The `generic-providers` feature SHALL enable the existing optional genai dependency, and `all-providers` SHALL include it. Default features and existing feature names SHALL remain unchanged. Generic configuration SHALL remain parseable without the feature, but provider construction SHALL fail with `UnsupportedCapability` naming `generic-providers`. Generic-only builds SHALL compile and serve both new protocols.

#### Scenario: feature disabled is a construction error

- **GIVEN** a valid generic provider entry in a build without `generic-providers`
- **WHEN** the entry is parsed and passed to the factory
- **THEN** parsing succeeds and construction returns an actionable feature-disabled error, not a compile error or fallback provider

### Requirement: Native chat protocols capture text and usage

Generic Anthropic and Gemini providers SHALL support chat streaming with base URL overrides, explicit service authentication, captured usage, and existing Camel event conversion. Both SHALL report embeddings unsupported and reject embed calls without I/O. Existing error mapping SHALL apply; Gemini 429 `RESOURCE_EXHAUSTED` SHALL map to retryable `RateLimit` with no stream retry-after value. The component SHALL NOT claim a new Gemini-specific quota taxonomy.

#### Scenario: Anthropic wiremock acceptance

- **GIVEN** a generic Anthropic provider built through the factory against a wiremock base URL with internal access explicitly allowed
- **WHEN** chat consumes an Anthropic SSE response
- **THEN** the request uses the configured model, `x-api-key`, and Anthropic messages path
- **AND** Camel emits the expected text and one Finished event with exact prompt/completion usage from the fixture

#### Scenario: Gemini wiremock acceptance

- **GIVEN** a generic Gemini provider built through the factory against a wiremock base URL with internal access explicitly allowed
- **WHEN** chat consumes a Gemini SSE response
- **THEN** the request uses the configured model, `x-goog-api-key`, and `streamGenerateContent` path with `alt=sse`
- **AND** Camel emits the expected text and one Finished event with exact prompt/completion usage from the fixture

#### Scenario: Gemini resource exhaustion is rate limiting

- **GIVEN** a Gemini wiremock endpoint answering HTTP 429 with `RESOURCE_EXHAUSTED`
- **WHEN** chat is attempted
- **THEN** it fails with retryable `RateLimit { retry_after: None }` and no successful Finished event

#### Scenario: generic embeddings fail clearly

- **GIVEN** either generic service
- **WHEN** capability checks or direct embed calls run
- **THEN** capability is false and embed returns `UnsupportedCapability` without a request

### Requirement: Generic providers preserve factory safety and policy composition

Generic base URL overrides SHALL undergo factory URL validation and adapter DNS pinning under the existing SSRF policy. Production defaults SHALL remain HTTPS at the documented native endpoints. Generic providers SHALL use existing timeout, retry, semaphore, pricing, and cache composition through provider-config accessors. No separate retry loop or concurrency implementation SHALL be introduced.

#### Scenario: private override is blocked by default

- **GIVEN** a generic provider whose override targets a loopback, private, or metadata address with the default public-HTTPS policy
- **WHEN** the factory constructs the provider
- **THEN** construction fails under the same rules as existing providers
- **AND** internal wiremock access requires the existing explicit internal-access policy

#### Scenario: shared policy fields are not dropped

- **GIVEN** generic entries with provider timeout, max concurrency, retry, pricing, and cache settings
- **WHEN** accessors and provider-map construction compose the provider
- **THEN** settings reach the existing wrappers with unchanged precedence and validation, including rejection of zero limits

### Requirement: Quota exhaustion has an explicit retryability regression

`QuotaExceeded` SHALL remain non-retryable, and `RateLimit` SHALL remain retryable regardless of whether retry-after is present. A dedicated named regression test and a retryability documentation line SHALL state this distinction. `LlmError` SHALL remain non-exhaustive.

#### Scenario: quota fails fast while throttling can retry

- **GIVEN** `QuotaExceeded`, `RateLimit { retry_after: None }`, and a RateLimit carrying a duration
- **WHEN** `is_retryable` is evaluated
- **THEN** quota returns false and both rate limits return true

### Requirement: Schema and operator documentation describe the generic path

A standalone JSON Schema at `schemas/llm-generic-provider.schema.json` SHALL describe one generic provider entry, including its discriminator, supported service names, required credentials/model, and shared policy fields. Schema tests SHALL check the service allowlist and required-field parity with runtime parsing using existing dependencies, reading the schema at test runtime rather than embedding it in library code. Its scope and maintenance SHALL be documented; generated route/endpoint schemas SHALL NOT be presented as global provider schemas. The LLM guide, crate README/CONTEXT, CONTEXT-MAP terminology, and ADR-0020 addendum SHALL document native endpoints, explicit credentials and model selection, feature availability, chat-only capability, and inherited retry policy. CONTEXT-MAP SHALL distinguish the LLM service selector from Tower Service and the Services architecture tier. The guide and ADR addendum SHALL explain that Gemini uses `RESOURCE_EXHAUSTED` for both throttling and daily/project quota exhaustion, so both receive bounded RateLimit retries under the existing mapping.

#### Scenario: schema agrees with configuration

- **GIVEN** the schema and runtime generic service selector
- **WHEN** parity tests inspect their supported service names and required fields and parse accepted/rejected fixtures
- **THEN** Anthropic/Gemini and required type/service/api_key/default_model agree and unknown services fail at runtime

#### Scenario: operator can configure either native protocol

- **GIVEN** the documented generic examples
- **WHEN** an operator follows the feature, credential, model, and base URL instructions
- **THEN** no legacy configuration migration or SDK knowledge is required
- **AND** examples distinguish application-level environment expansion from direct deserialization

### Requirement: Transport client policy separates chat from decision

The component SHALL build its hardened reqwest clients without a client-wide
total timeout, from a per-caller `LlmHttpPolicy` of `connect` (10 s) and
`read_idle: Option<Duration>`. The chat/embed policy SHALL carry a 600 s
transport read-idle guard (`read_idle = Some(600s)`); the decision policy
SHALL carry none (`read_idle = None`) because reqwest 0.13.5 `read_timeout` is
client-wide, also bounds time-to-headers, and has no per-request override.
The public `hardened_http_client_with_pinning` / `hardened_http_client`
signatures SHALL be unchanged and delegate with the chat policy. DNS pinning,
`redirect(Policy::none())`, `no_proxy()`, `connect_timeout(10s)`, and the lazy
`OnceCell` build-once pattern SHALL be preserved. No value in the policy SHALL
be derived from `timeout_secs`. The chat path SHALL have no hidden client-wide
total timeout. The bounds in force are: the connect bound (10 s), the
read-idle guard (inactivity between consecutive reads or until headers
arrive), and the configured deadline — the materialized-mode total
(`apply_timeout`) or, in streaming mode, the per-chunk activity timeout.
Which guard fires first depends on the configuration; no guard is required to
fire after the configured deadline.

#### Scenario: Read-idle guard fires before a longer configured deadline

- **GIVEN** a chat endpoint that sends headers and then stalls, with
  `timeout_secs = 900`
- **WHEN** 600 s pass with no response activity
- **THEN** the call ends with `TransportTimeout { phase: Idle, after: 600s }` —
  the read-idle guard fires before the configured deadline

#### Scenario: Body read longer than 30 s completes under a 90 s deadline

- **GIVEN** the real hardened chat-policy client against a staged response
  server that sends headers immediately and delays the first body chunk by a
  simulated 45 s (paused clock), with `timeout_secs = 90`
- **WHEN** a chat completion runs
- **THEN** it completes successfully — no transport wall fires at 30 s

#### Scenario: Decision client has no read-idle guard

- **GIVEN** `LlmHttpPolicy::decision()`
- **WHEN** the decision client is built
- **THEN** it carries no client-wide `read_timeout`, and each decision request
  keeps its own per-request `.timeout(configured)`

#### Scenario: Hung chat connection is still bounded

- **GIVEN** a chat endpoint that sends headers and then never sends another
  byte, with `timeout_secs` unset
- **WHEN** a chat completion runs
- **THEN** the read-idle guard ends the call after 600 s of no response
  activity (not silently forever)

### Requirement: Response payload caps bound chat and embed reads

The LLM provider adapter SHALL cap accepted response payload growth per path:
chat (streamed and materialized) at `MAX_CHAT_RESPONSE_BYTES` (8 MiB of UTF-8
text bytes), embed at `MAX_EMBED_RESPONSE_BYTES` (64 MiB of decoded f32
vector bytes). Streaming enforcement SHALL apply to genai-backed providers
(the genai adapter stream loop serves openai, ollama, and generic providers);
materialized enforcement SHALL apply in the producer accumulation loop for
all providers. Direct streaming from non-genai providers (the test mock,
custom adapters) through the producer passthrough is out of scope and SHALL
be recorded as residual. Embed enforcement SHALL happen at the Camel
conversion boundary (genai reads the embed JSON before Camel sees data).
The limit is inclusive: a payload of exactly the cap
is accepted; one byte more is rejected. A breach SHALL fail with
`LlmError::ResponseTooLarge` naming the path, the cap, and the attempted
cumulative counted bytes (UTF-8 byte counting for text, f32 byte counting for
vectors, overflow-safe accumulation); it SHALL NOT be classified retryable.
These caps are safety budgets on accepted payloads — they are not wire-body
or process-memory guarantees, and genai SDK-internal buffering (SSE lines,
oversized individual events, captured tool arguments, the embed JSON body,
genai error bodies) stays out of scope. A response at or below the cap SHALL
be delivered byte-identically to the pre-cap behavior. `decision/http.rs`'s
`read_capped` and `MAX_DECISION_RESPONSE_BYTES` SHALL remain unchanged.

#### Scenario: under-cap chat response completes byte-identically

- **GIVEN** a staged provider whose streamed completion totals less than the
  chat cap
- **WHEN** the materialized chat path consumes the stream
- **THEN** the accumulated text equals the fixture exactly and no cap error
  is raised

#### Scenario: exactly-cap payload is accepted

- **GIVEN** a streamed or materialized payload whose UTF-8 byte count equals
  `MAX_CHAT_RESPONSE_BYTES` exactly
- **WHEN** the cap check runs on each chunk
- **THEN** the payload is accepted in full and no cap error is raised

#### Scenario: cap-plus-one payload is rejected

- **GIVEN** a payload whose byte count is `MAX_CHAT_RESPONSE_BYTES + 1`
- **WHEN** the breaching chunk is counted
- **THEN** the call fails with `ResponseTooLarge` naming the path and cap,
  with `read_bytes` reporting the attempted cumulative count

#### Scenario: over-cap streamed chat aborts while reading

- **GIVEN** a staged provider streaming an SSE body whose accepted text
  exceeds the chat cap
- **WHEN** the genai stream loop counts forwarded bytes past the cap
- **THEN** the stream terminates with `ResponseTooLarge` naming
  `chat_stream`, the cap value, and the counted bytes
- **AND** no chunk that would push the count past the cap is forwarded, and
  no `Finished` event is emitted

#### Scenario: oversized first delta forwards nothing

- **GIVEN** a stream whose first chunk alone exceeds the chat cap
- **WHEN** the stream loop checks the first chunk
- **THEN** no delta is forwarded and the stream terminates with
  `ResponseTooLarge`

#### Scenario: multibyte text is counted by bytes not chars

- **GIVEN** a stream of multibyte UTF-8 chunks (e.g. CJK text) whose byte
  total exceeds the cap while its char count stays below it
- **WHEN** the cap counts bytes
- **THEN** the breach fires on byte count and the error reports byte counts

#### Scenario: over-cap materialized accumulation aborts before storing

- **GIVEN** a provider (mock) emitting deltas whose total exceeds the chat cap
- **WHEN** the materialized loop in `producer.rs` checks the accumulated
  byte count before appending
- **THEN** the call fails with `ResponseTooLarge` naming
  `chat_materialized` and the cap, and no partial `MaterializedResult` is
  produced

#### Scenario: producer consumer observes a Camel error on breach

- **GIVEN** a materialized chat exchange whose payload breaches the cap
- **WHEN** the producer surfaces the failure to the exchange
- **THEN** the caller observes a `CamelError` (mapped from
  `ResponseTooLarge`), not a truncated success

#### Scenario: deltas delivered before the breach are not rolled back

- **GIVEN** a streaming chat call that forwarded several deltas below the cap
- **WHEN** the next delta breaches the cap and the stream aborts with
  `ResponseTooLarge`
- **THEN** the caller retains the already-delivered deltas, and the terminal
  error is the cap error

#### Scenario: streaming producer consumer observes deltas then a terminal Camel error

- **GIVEN** a genai-backed streaming chat exchange whose payload breaches the
  cap mid-stream, with several deltas already delivered
- **WHEN** the breach terminates the returned streaming body
- **THEN** the caller received the earlier deltas, then a terminal
  `CamelError::ProcessorError` whose text names the path, the cap, and the
  counted bytes, and no `Finished` event is emitted

#### Scenario: under-cap streaming is unchanged

- **GIVEN** a streamed completion below the cap with deltas of any size
- **WHEN** the caller consumes the stream
- **THEN** delta content, ordering, and completion semantics are identical to
  the pre-cap behavior

#### Scenario: over-cap embed aborts at the Camel boundary

- **GIVEN** a staged embed provider whose decoded embeddings exceed the embed
  cap (exercised via the test cap override)
- **WHEN** `embed()` sums the decoded vector bytes before building
  `EmbedResponse`
- **THEN** the call fails with `ResponseTooLarge` naming `embed`, the cap,
  and the counted bytes, and no `EmbedResponse` is returned to the caller

#### Scenario: cumulative multi-vector embed sum is checked

- **GIVEN** an embed response with multiple vectors whose individual sizes
  are small but whose cumulative byte sum exceeds the cap
- **WHEN** `embed()` accumulates the per-vector byte counts with
  overflow-safe arithmetic
- **THEN** the breach fires on the cumulative sum, not any single vector

#### Scenario: under-cap embed response is byte-identical

- **GIVEN** a staged embed provider returning vectors within the cap
- **WHEN** `embed()` runs
- **THEN** the returned embeddings match the fixture exactly and no cap error
  is raised

#### Scenario: cap error is not retryable

- **GIVEN** a `ResponseTooLarge` error
- **WHEN** the retry loop consults `is_retryable`
- **THEN** the error is not retried

#### Scenario: cap breach never truncates silently

- **GIVEN** any capped path whose input breaches its cap
- **WHEN** the cap check fires
- **THEN** the caller observes an error result — never a truncated success,
  and the decision path's `read_capped` behavior is untouched

### Requirement: Transport error text redacts the attached request URL

The shared transport-error mapping (`map_reqwest_error`) SHALL NOT include
userinfo, query, or fragment content of the URL attached to a
`reqwest::Error` in the display text of the `LlmError` it produces. When the
error carries an attached URL, the `Network` arm SHALL emit the reqwest kind
message with that URL rendered through `camel_api::redact::redact_url`
(userinfo masked to `***`, query and fragment contents replaced by
`?[redacted]` / `#[redacted]` sentinels in first-occurrence order, output
capped at 256 bytes), preserving the redacted authority (`***@host:port`,
subject to the same 256-byte cap) for diagnosability. The redaction SHALL be
implemented as a private pure formatter over (display text, attached URL) so
every branch is unit-testable without depending on reqwest-internal
construction. When the ` for url (...)` suffix reqwest appends for the
attached URL cannot be located in the display text, the formatter SHALL emit
exactly `request to {redacted url} failed` and SHALL NOT echo any part of
the raw display text. Errors without an attached URL pass through with the
reqwest kind message unchanged. Variant selection (Network vs Timeout vs
TransportTimeout and their parameters) SHALL remain exactly as specified in
the transport-error mapping requirement. This obligation covers every caller
of the shared helper — the genai chat adapter and the decision HTTP adapters,
whose current call sites map send/body errors only (a non-2xx status on a
successful send is classified separately, and genai status handling goes
through `ResponseFailedStatus` → the status mapping); opaque non-reqwest
boxed errors carry no redaction guarantee.

#### Scenario: an attached userinfo URL never leaks credentials

- **GIVEN** a mapped transport error with a URL attached via
  `reqwest::Error::with_url`:
  `http://user:secret@127.0.0.1:<refused-port>/v1/models?markerkey=markervalue#markerfrag`
- **WHEN** the raw error display text is asserted to contain `user:secret`,
  `markervalue`, and `markerfrag` before mapping (guarding against a vacuous
  fixture), and the error is mapped through the shared helper on the Network
  arm
- **THEN** the result is `LlmError::Network`, and the test
  `network_text_redacts_attached_url` passes asserting: the display text
  does not contain `secret`, `user:secret`, `markerkey`, `markervalue`, or
  `markerfrag`; it contains the redacted authority `***@127.0.0.1:<port>`
  and the sentinels `?[redacted]#[redacted]`

#### Scenario: decision-path deadline classification is unchanged

- **GIVEN** a non-connect timeout error (per-request deadline, decision
  policy has no read-idle guard) whose attached URL carries userinfo
- **WHEN** the error is mapped on the decision path with a per-request total
- **THEN** the test `decision_deadline_timeout_ignores_url_text` passes
  asserting the result is `Timeout(total)` exactly as before and no URL text
  appears in the display

#### Scenario: suffix mismatch fails closed

- **GIVEN** the private formatter invoked with a display text that contains
  the unredacted URL in a format other than reqwest's ` for url (...)`
  suffix, and the attached URL
- **WHEN** the formatter runs
- **THEN** the test `network_text_suffix_mismatch_fails_closed` passes
  asserting the output is exactly `request to {redact_url(attached_url)}
  failed` — no prefix, suffix, or other fragment of the raw display text
  appears

#### Scenario: URL-less transport errors pass through unchanged

- **GIVEN** a mapped transport error whose URL was removed via
  `reqwest::Error::without_url` (owned fixture; the public shape of an error
  carrying no attached URL)
- **WHEN** the error is mapped through the shared helper
- **THEN** the test `network_text_without_url_passthrough` passes asserting
  the display text is the bare reqwest kind message (`error sending
  request`), unchanged from the pre-change behavior

### Requirement: Body-derived error details are control-character free

The component SHALL replace every control character (`char::is_control`)
with `?` in provider-body-derived error detail text before that text
becomes part of an `LlmError` display string. Body text that maps through
`truncate_body` (the `map_status` detail arms, the decision 413/415 arm,
and the webc JSON-failure details) SHALL be sanitized AFTER the existing
byte-cap truncation, so `MAX_BODY_ERROR_BYTES`, the `...[truncated]`
suffix, and the UTF-8 boundary-safe cut position are unchanged; output
length SHALL NOT exceed the pre-sanitization length. The fallback status
arm (`LlmError::provider("HTTP {status}: {body}")`) SHALL pass the body
part through `truncate_body` (bounded, sanitized) before the outer
`Provider` cap. The genai `ChatResponse { body }` protocol mapping SHALL
route through the `LlmError::protocol` constructor, which sanitizes the
prefixed body render BEFORE its own 200-byte cut. The webc
`ResponseFailedNotJson` and `ResponseFailedInvalidJson` variants SHALL
produce a bounded, sanitized `LlmError::Network` detail (retryability
unchanged from the current fall-through). Quota classification SHALL read
the raw body — defined as the input to `map_status` before any display
processing (the decision path's existing 8 MiB cap and API-key redaction
are preserved) — so control characters inside a JSON body SHALL NOT
change `is_insufficient_quota` classification. The reqwest transport path
(`map_reqwest_error`) is a separate branch and keeps the "Transport error
text redacts the attached request URL" requirement's existing behavior,
whose canonical regression tests remain authoritative.

#### Scenario: control characters in a 401 body are replaced

- **WHEN** a provider responds `401` with a body containing `\n`, `\r`,
  `\t`, `\0`, and ESC bytes inside visible text
- **THEN** the `AuthFailed` detail contains no control character (each
  replaced by `?`) and no raw newline survives

#### Scenario: 400 / 413 / 415 / 503 bodies are sanitized per variant

- **WHEN** error bodies containing control characters map through
  `map_status` (400 → `InvalidRequest`, 503 → `ProviderUnavailable`) or
  through the decision arm for each of 413 and 415 → `InvalidRequest`
- **THEN** each emitted detail string contains no control character

#### Scenario: fallback status arm sanitizes the body part

- **WHEN** a response carries a status with no dedicated arm (e.g. `418`)
  and its body contains control characters
- **THEN** the mapped `Provider` error text contains no control character
  and stays within the display cap

#### Scenario: multibyte body truncation pins the sanitize-after order

- **WHEN** `truncate_body` receives a 202-byte body consisting of U+0085
  (2 bytes), 197 ASCII bytes, then `é` and `Z` (cut boundary inside `é`)
- **THEN** the result is `?` followed by the 197 ASCII bytes followed by
  `...[truncated]`, contains no `é`, and does not panic

#### Scenario: quota classification reads the raw body

- **WHEN** a `429` body is newline/tab-formatted JSON whose
  `error.code == "insufficient_quota"` marker sits beyond byte 200 of the
  raw input to `map_status`
- **THEN** `is_insufficient_quota` returns `true` on that raw input and
  the mapped `QuotaExceeded` detail carries the sanitized, truncated
  (control-free) form

#### Scenario: chat-response body echo is bounded and sanitized

- **WHEN** a genai `ChatResponse { body }` error carries a JSON string
  document consisting of a literal raw U+0085, 175 `a` bytes, then `é`
  and `Z` (the prefixed render exceeds 200 bytes both raw and
  sanitized; raw U+0085 is valid inside a JSON string, while ASCII
  newlines would be escaped)
- **THEN** the mapped `Protocol` error text contains no control
  character, retains the `chat response error: ` prefix, `?`, the 175
  `a` bytes and the `é` (proving sanitization happens BEFORE the cut),
  drops the `Z`, and ends with `...[truncated]`

#### Scenario: webc JSON-failure variants produce bounded sanitized Network details

- **WHEN** the embedding path fails with genai webc
  `ResponseFailedNotJson { content_type, body }` or
  `ResponseFailedInvalidJson { body, cause }` where the body contains
  control characters and exceeds the display cap
- **THEN** each maps to `LlmError::Network` whose text is control-free
  and bounded, and neither maps to a different taxonomy variant

