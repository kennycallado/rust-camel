# Validator Component

Schema validation component for the `validator:` URI scheme. It validates XML with an XSD
bridge and validates JSON and YAML schemas in-process.

## Glossary

**ValidatorComponent**:
Component factory for the `validator:` scheme. `ValidatorComponent::new()` owns one shared
`XsdBridgeBackend` and uses it for all XSD Endpoints that it creates.
_Avoid_: validator service, schema component

**ValidatorProducer**:
Producer that validates an Exchange body or configured header against the Endpoint's schema.
Validation failure returns a `CamelError` to the Route error handler.
_Avoid_: filter, consumer

**XsdBridgeBackend**:
Owner of the `xml-bridge` child process, gRPC channel, XSD schema cache, and reconnect re-seed.
The backend starts the child process lazily when the first XSD validation needs it.
_Avoid_: validator lifecycle service, embedded XML validator

## XSD bridge lifecycle

The validator crate does not implement `Lifecycle` for `XsdBridgeBackend`. Therefore,
`CamelContext::stop()` does not clean up the `xml-bridge` child process by itself.

`camel run` registers the CLI-side `BridgeCleanup` lifecycle service. Its `stop()` method calls
`XsdBridgeBackend::shutdown()`. Library embedders must retain the value returned by
`ValidatorComponent::xsd_bridge_backend()` and call `shutdown().await` when it is `Some`.
This requirement applies after an XSD route starts the bridge. JSON and YAML validation do not
start the bridge.

## Schema-set discovery and resolution

Rust owns confined filesystem discovery. It walks the transitive `xs:import`/`xs:include` closure
reachable from the root schema file inside that file's parent directory (the canonicalized,
confined root), then transmits the resulting schema set in memory. Discovery enforces four caps:
256 resource entries, 8 MiB total bytes, 128 aliases, and import depth 32. An `xs:import` or
`xs:include` absolute URI must match a supplied `schemaAliases` entry; an absolute filesystem path
is refused. A virtual path containing a backslash, a question mark, or a hash — literal, or produced by the single percent-decode applied to alias values and resolved import targets — is refused, as is any resource whose XML declares a DOCTYPE; both refusals happen at endpoint creation, before any bridge call (a fail-closed superset of the Java bridge, which re-checks only the backslash after decoding).

The operator URI syntax is:

```text
validator:<schema-path>[?...&schemaAliases=<percent-encoded JSON object>]
```

`schemaAliases` accepts one JSON object percent-encoded once. It maps absolute schema URIs to root-relative virtual paths.
For example, `schemaAliases=%7B%22http%3A%2F%2Fexample.com%2Fp.xsd%22%3A%22a%2Fparent.xsd%22%7D`
decodes once to `{"http://example.com/p.xsd":"a/parent.xsd"}`.
Malformed values, duplicated `schemaAliases` query parameters, or more than 128 entries fail endpoint creation before the bridge starts.

The Java bridge resolves only from the transmitted in-memory set. Its supplied-key resolver never
fetches: no network and no filesystem access occur, and the XXE posture is unchanged.

## Negative refusal cache

`XsdBridgeBackend` memoizes only deterministic refusals: a `ValidatorError` that
`is_deterministic_refusal()` classifies (exactly `CompilationFailed`, from a `COMPILATION_FAILED`
bridge response). The memo key is `(SchemaId, generation)` — schema-set identity plus bridge
generation — so a repeated registration of a refused set returns the stored typed error without
another RPC or recompile. Transient transport errors and all other response kinds are never
memoized and retry on the next attempt. `launch_and_seed` clears the memo on every generation bump,
so each refusal is re-attempted once per bridge process. Insertion is generation-fenced under the
published-channel read guard, which spans the insert. `refusals` and `schemas` share the
`schema_cache_max_entries` budget: a new refusal at the combined bound clears `refusals`, refusal
entries yield to new successes, and a success cache already at capacity prevents caching new
refusals (per-Exchange retry, unchanged behavior). No new configuration.

## Failed reseed

Any failed `reseed_with_channel` registration clears the entire `schemas` cache before
returning the exact original error. The error preserves its variant, message, source, and
retryability classification. The failure emits one `error!` log and, when observability is
configured, increments the one `e:validator:reconnect-reseed` metric.

Only `launch_and_seed` performs the launch-failure lifecycle: it stops the failed replacement
process, sets `BridgeState::Degraded`, leaves the channel unpublished, and leaves the generation
unchanged. Detached `on_reconnect` performs no lifecycle actions and creates no new generation.

After a failed launch, the next generation starts with an empty cache and registers schemas on
demand, including children, before validation. Fresh registrations after a detached failure may
remain in the published generation and replay on a later restart.

A failed reseed is not a refusal-cache lifecycle event: the refusal memo is untouched by a failed
launch or publication. The existing refusal-cache clearing rules — successful generation
publication, combined-bound eviction, and limit shrink — remain unchanged.

## `non_exhaustive` posture

ADR-0049 limits the workspace `#[non_exhaustive]` policy to contract crates. This component is
not a contract crate, so the policy does not apply to `SchemaType`, `ValidatorError`, or
`BridgeState`. These public enums remain exhaustive under the current policy. Reassess this
posture if an enum becomes a cross-crate contract, such as an operator-facing health state.

## Log-level policy

Per ADR-0012, this component's `error!` sites are categorized as:

### Bridge reconnect (xsd_bridge)

- **(e) outside-contract** (`XsdBridgeBackend::reseed_with_channel`, xsd_bridge.rs L605): re-seed schema failed after bridge reconnect
  (transient recovery, NOT validation failure). Calls
  `metrics().increment_errors(route_id, "e:validator:reconnect-reseed")` BEFORE the `error!`.
  The metric is the operator signal; `error!` provides loud log visibility. Both stay.
