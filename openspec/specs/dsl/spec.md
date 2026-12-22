# dsl Specification

## Purpose
The declarative route DSL. It defines step kinds such as `remove_header`,
endpoint `parameters` maps, route-level circuit-breaker fallbacks,
error-handler exception clauses, `.test.yaml` discovery exclusion, and
`${env:}` interpolation for routes and OpenAPI generation.
## Requirements
### Requirement: remove_header declarative step

The DSL SHALL provide a `remove_header` declarative step that removes a single
named header from the exchange input message headers.

#### Scenario: remove an existing input header

- **GIVEN** a route containing `- remove_header: { key: CamelHttpPath }` and
  an exchange whose input message has header `CamelHttpPath` set
- **WHEN** the step executes
- **THEN** the header `CamelHttpPath` is absent from `exchange.input.headers`
  and all other input headers are preserved

#### Scenario: remove a non-existent key is a no-op

- **GIVEN** a route containing `- remove_header: { key: X-Not-Present }` and
  an exchange whose input message does NOT have header `X-Not-Present`
- **WHEN** the step executes
- **THEN** the exchange passes through unchanged and the step completes
  successfully (no error)

#### Scenario: input-only removal preserves output header

- **GIVEN** a route containing `- remove_header: { key: X-Shared }` and an
  InOut exchange where BOTH the input message and the output message carry
  header `X-Shared`
- **WHEN** the step executes
- **THEN** header `X-Shared` is removed from `exchange.input.headers` but is
  PRESERVED on `exchange.output.headers` (removal is input-only, matching
  SetHeader semantics)

#### Scenario: empty or whitespace-only key is rejected at compile time

- **GIVEN** a route containing `- remove_header: { key: "   " }` (whitespace
  only, treated as empty by `trim().is_empty()`)
- **WHEN** the route is compiled
- **THEN** compilation fails with an error message mentioning `remove_header`
  and the empty-key constraint (same guard as `set_header`)

### Requirement: remove_header in the route JSON schema

The route JSON schema (`route-schema.json`) SHALL include `remove_header` as a
valid step so that `camel-lint` accepts routes that use it.

#### Scenario: lint accepts a route with remove_header

- **GIVEN** the canonical route JSON schema and a route YAML containing a
  `remove_header` step with a non-empty `key`
- **WHEN** the route is validated against the schema
- **THEN** validation passes (the step is recognized as a permitted step kind)

### Requirement: CircuitBreaker route-level fallback sub-pipeline

The DSL SHALL accept an optional `fallback:` sub-pipeline (a list of steps) on the
route-level `circuit_breaker` configuration. When the circuit is open, the runtime SHALL
execute the fallback sub-pipeline instead of failing with `CircuitOpen`. Absent or empty
`fallback` SHALL produce identical behavior to today (no fallback processor configured).
The fallback sub-pipeline SHALL be part of the canonical route contract: it serializes
as a list of canonical steps and survives the canonical roundtrip.

#### Scenario: fallback declared in YAML parses and compiles

- **GIVEN** a YAML route with `circuit_breaker: { failure_threshold: 1, open_duration_ms: 60000, fallback: [ cache_peek_stale: { repository: persistent, key: "tile-xyz" } ] }`
- **WHEN** the route is parsed and compiled
- **THEN** parsing succeeds, the compiled route's circuit breaker runs the fallback
  sub-pipeline when the circuit is open, and the route schema
  (`route-schema.json`, both copies) validates the shape

#### Scenario: absent or empty fallback leaves behavior unchanged

- **GIVEN** a YAML route with `circuit_breaker: { failure_threshold: 1, open_duration_ms: 60000 }` (no `fallback` key)
- **WHEN** the route is compiled
- **THEN** `CircuitBreakerConfig.fallback` is `None` and route behavior is
  indistinguishable from a route compiled before this requirement existed

#### Scenario: open circuit executes the fallback sub-pipeline

- **GIVEN** a route whose circuit breaker has a `fallback: [ cache_peek_stale: { repository: persistent, key: "tile-xyz" } ]` and whose circuit is open
- **WHEN** an exchange arrives
- **THEN** the fallback sub-pipeline runs and the exchange body is produced by it
  (for the peek: the post-expiry cached value), instead of `CircuitOpen` propagating

#### Scenario: stopped fallback yields a clean outcome

- **GIVEN** a route whose circuit is open and whose fallback sub-pipeline stops (e.g.
  `cache_peek_stale` MISS with the default `on_miss: stop` policy)
- **WHEN** the fallback sub-pipeline signals stop
- **THEN** the circuit breaker fallback path surfaces `Ok(exchange)` with the Exchange
  state intact — no `CircuitOpen` and no error escapes, because the composed fallback
  pipeline already translates Stop to `Ok` at its `into_tower_result` boundary
  (ADR-0024/0025 single-translation-site)

#### Scenario: canonical roundtrip preserves fallback steps

- **GIVEN** a canonical route spec with `circuit_breaker.fallback` containing canonical steps
- **WHEN** the spec is serialized and deserialized back
- **THEN** the fallback step list is preserved, and routes serialized before this
  requirement (no `fallback` key) deserialize with an empty fallback

#### Scenario: unknown fields remain rejected

- **GIVEN** a YAML route with `circuit_breaker: { failure_threshold: 1, unknown_key: 1 }`
- **WHEN** the route is parsed
- **THEN** parsing fails with an unknown-field error (`deny_unknown_fields` intact)

#### Scenario: invalid nested fallback steps are rejected

- **GIVEN** a canonical route spec whose `circuit_breaker.fallback` contains an invalid
  step (e.g. an empty body where one is required)
- **WHEN** the canonical contract is validated
- **THEN** validation fails naming the fallback step (the same validations that apply to
  top-level steps recurse into `circuit_breaker.fallback`)

#### Scenario: builder reverse path fails closed on opaque fallback

- **GIVEN** a programmatic `CircuitBreakerConfig` with a compiled fallback processor
  (`BoxProcessor`)
- **WHEN** camel-builder attempts to reconstruct a canonical route spec from it
- **THEN** the reconstruction fails with an explicit error naming the opaque fallback
  (no silent loss, ADR-0016); DSL and canonical authored routes are unaffected

### Requirement: parameters map on endpoint surfaces

The DSL SHALL accept an optional `parameters` map (deserialized as `BTreeMap<String,String>`, defaulting to empty) alongside the URI on every endpoint-bearing surface — `from`, `to`, `wire_tap`, `enrich`, and `poll_enrich` — in the authoring AST:

- AST (`crates/camel-dsl/src/route_ast.rs`): `ToStep`, `WireTapStep`, `EnrichStep`, and `PollEnrichStep` (the latter two via the shared `EnrichBody` shorthand and `EnrichConfig` full form) gain a `parameters` field alongside their raw `uri`; the route-level `from` surface gains the same. The AST holds the RAW pair (uri string + parameters map), unmerged.
- Model (`crates/camel-dsl/src/model.rs`): `DeclarativeRoute.from`, `ToStepDef`, `WireTapStepDef`, and `EnrichStepDef` (used by both `enrich` and `poll_enrich` steps) receive the canonical merged URI — the AST→model lowering in `yaml.rs` (shared by the YAML and JSON authoring paths) collapses the raw pair via `EndpointUri::to_canonical_string()` into the existing `uri: String`, and `compile.rs` consumes canonical model URIs only.

Values SHALL be strings: YAML/JSON scalar coercion (e.g. `password: 0123` parsed as int, `enabled: on` parsed as bool) SHALL be a deserialization error naming the offending key, not a silent coercion. The endpoint AST structs (`ToStep`, `WireTapStep`, `EnrichStep`, `PollEnrichStep`, `EnrichConfig`) SHALL be `#[non_exhaustive]`.

Concrete shapes (YAML; JSON is the mechanical translation):

```yaml
# from
- from: timer:tick
  parameters:
    period: "1000"
# to
- to: kafka:orders
  parameters:
    brokers: my-host:9092
# wire_tap
- wire_tap: log:audit
  parameters:
    showBody: "true"
# enrich (shorthand uri form and full form)
- enrich: db:query
  parameters:
    dataSource: customers
- enrich:
    uri: db:query
    parameters:
      dataSource: customers
    strategy: ...
# poll_enrich (shares the EnrichBody shapes)
- poll_enrich: file:inbox
  parameters:
    delay: "500"
```

#### Scenario: to step with parameters compiles to the canonical merged URI

- **GIVEN** a route with `to: kafka:orders` and `parameters: {brokers: my-host:9092}`
- **WHEN** the route compiles
- **THEN** the resulting step URI is `kafka:orders?brokers=my-host:9092`

#### Scenario: from with parameters merges identically

- **GIVEN** a route with `from: timer:tick` and `parameters: {period: "1000"}`
- **WHEN** the route compiles
- **THEN** the resulting `from_uri` equals `timer:tick?period=1000`

#### Scenario: Equivalent query-string and parameters forms produce identical output

- **GIVEN** one route using `to: log:out?showBody=true` and another using `to: log:out` with `parameters: {showBody: "true"}`
- **WHEN** both compile
- **THEN** the resulting step URIs are byte-identical

#### Scenario: Non-string parameter values are rejected

- **GIVEN** `parameters: {retries: 3}` (YAML integer)
- **WHEN** the route deserializes
- **THEN** deserialization fails with an error naming the offending key `retries`

#### Scenario: Duplicate key between query string and parameters is a compile error

- **GIVEN** `to: kafka:orders?brokers=a` with `parameters: {brokers: b}`
- **WHEN** the route compiles
- **THEN** compilation fails with an error naming `brokers` and both sources; no output is produced

#### Scenario: wire_tap with parameters compiles to the canonical merged URI

- **GIVEN** a route with `wire_tap: log:audit` and `parameters: {showBody: "true"}`
- **WHEN** the route compiles
- **THEN** the resulting wire-tap step URI is `log:audit?showBody=true`

#### Scenario: enrich with parameters compiles to the canonical merged URI, in both forms

- **GIVEN** one route using shorthand `enrich: db:query` + `parameters: {dataSource: customers}` and another using the full form `enrich: {uri: db:query, parameters: {dataSource: customers}}`
- **WHEN** both compile
- **THEN** each resulting enrich step URI is `db:query?dataSource=customers`, and the two outputs are byte-identical

#### Scenario: poll_enrich with parameters compiles to the canonical merged URI

- **GIVEN** a route with `poll_enrich: file:inbox` and `parameters: {delay: "500"}`
- **WHEN** the route compiles
- **THEN** the resulting poll_enrich step URI is `file:inbox?delay=500`

#### Scenario: Duplicate key between full-form and step-level parameters fails closed

- **GIVEN** an `enrich` full form `{uri: db:query, parameters: {dataSource: customers}}` with step-level `parameters: {dataSource: other}` declaring the same key in both maps (the same both-set shape on `poll_enrich`), and the same full form with disjoint step-level `parameters: {timeout: "5000"}`
- **WHEN** the route compiles
- **THEN** the overlapping key makes compilation fail with the duplicate-key error naming `dataSource` (no output), and the disjoint case produces the step URI `db:query?dataSource=customers&timeout=5000` containing parameters from both maps

### Requirement: RouteBuilder parameters parity

The `camel-builder` RouteBuilder surface SHALL offer an optional `.parameters(BTreeMap<String,String>)` that records a pending parameter map attaching to the most recent endpoint slot: the `from` endpoint when called before any step, and the `to`/`wire_tap`/`enrich`/`poll_enrich` step when called immediately after one. The method SHALL follow the builder's consuming-`self` signature style; misuse SHALL NOT panic — a pending map with no endpoint slot to attach to, or a duplicate-key conflict against the slot's URI query, SHALL surface as an error at `build()` through the established builder error policy.

#### Scenario: RouteBuilder parameters on to merge identically to the DSL

- **GIVEN** `RouteBuilder::from("timer:tick")` followed by `.to("log:out")` and `.parameters({showBody: "true"}.into())`
- **WHEN** `build()` succeeds
- **THEN** the resulting step URI equals `log:out?showBody=true`

#### Scenario: RouteBuilder parameters on from merge identically

- **GIVEN** `RouteBuilder::from("timer:tick")` followed immediately by `.parameters({period: "1000"}.into())` and then any step
- **WHEN** `build()` succeeds
- **THEN** the resulting `from_uri` equals `timer:tick?period=1000`

#### Scenario: RouteBuilder parameters on wire_tap, enrich, and poll_enrich

- **GIVEN** builders with `.wire_tap("log:audit")` + `.parameters({showBody: "true"})`, `.enrich("db:query")` + `.parameters({dataSource: customers})`, and `.poll_enrich("file:inbox", 1000)` + `.parameters({delay: "500"})`
- **WHEN** `build()` succeeds
- **THEN** the step URIs equal `log:audit?showBody=true`, `db:query?dataSource=customers`, and `file:inbox?delay=500` respectively

#### Scenario: RouteBuilder parameters with no pending endpoint fails at build

- **GIVEN** `.parameters(...)` called when the only prior call is another `.parameters(...)` or a non-endpoint step such as `.log(...)`
- **WHEN** `build()` is called
- **THEN** `build()` returns an error through the builder error policy (no panic)

#### Scenario: RouteBuilder duplicate key fails closed at build

- **GIVEN** a `.to("kafka:orders?brokers=a")` step with `.parameters` containing `brokers`
- **WHEN** `build()` is called
- **THEN** `build()` returns the same duplicate-key error class the declarative DSL produces

### Requirement: Reserved test suffix in route discovery

Route discovery SHALL treat file names ending in `.test.yaml` or `.test.yml`
as camel test documents, never as route documents. When a wildcard pattern
(default glob, `Camel.toml` `routes` entry, or `--routes` value) matches a
reserved-suffixed file (`.test.yaml`/`.test.yml`/`.job.yaml`/`.job.yml`),
discovery SHALL skip the file with no error. When an explicit pattern with
no glob metacharacters names a reserved-suffixed file, discovery SHALL fail
with a `ReservedDocumentSuffix` error whose message names the file and names
`camel test` or `camel job` as the correct action. The suffix predicates
(`is_test_document`, `is_job_document`, `is_reserved_document`) SHALL be
defined in `camel-api` (`reserved_suffix` module — the crate visible to both
sides of the lint/runtime hex boundary) and re-exported by
`camel-dsl::discovery`, preserving the single source of truth consumed by
the CLI (run, watch, lint), discovery internals, and the `camel-lint`
engine. No consumer SHALL keep a private suffix copy.

#### Scenario: wildcard glob skips colocated test document

- **GIVEN** a directory containing `routes/demo.yaml` and `routes/demo.test.yaml`
- **WHEN** discovery runs with pattern `routes/*.yaml`
- **THEN** `demo.yaml` loads as a route and `demo.test.yaml` is skipped with no error

#### Scenario: explicit Camel.toml routes entry skips test document

- **GIVEN** `Camel.toml` with `routes = ["routes/*.yaml"]` and a colocated `routes/demo.test.yaml`
- **WHEN** `camel run` starts
- **THEN** discovery skips the test document and startup succeeds

#### Scenario: explicit no-wildcard naming errors

- **GIVEN** an invocation `camel run --routes routes/demo.test.yaml`
- **WHEN** discovery runs
- **THEN** discovery fails with a `ReservedDocumentSuffix` error naming `demo.test.yaml` and instructing the user to run `camel test` instead

#### Scenario: literal job document naming errors

- **GIVEN** an invocation `camel run --routes jobs/nightly.job.yaml`
- **WHEN** discovery runs
- **THEN** discovery fails with a `ReservedDocumentSuffix` error naming `nightly.job.yaml` and instructing the user to run `camel job` instead

#### Scenario: test-json names stay governed by JSON gating

- **GIVEN** a file named `routes/x.test.json` matched by `routes/*.json`
- **WHEN** discovery runs
- **THEN** the file is not treated as test-suffixed (test documents are YAML-only) and the existing JSON pattern gating applies unchanged

#### Scenario: re-export keeps the discovery path stable

- **GIVEN** consumers importing `camel_dsl::discovery::is_reserved_document` (CLI lint/test/job, corpus gates, integration harness)
- **WHEN** the predicate definition moves to `camel-api` with a `camel-dsl` re-export
- **THEN** all existing import paths and behavior stay unchanged, and the camel-lint engine consumes the same predicate without depending on `camel-dsl`

### Requirement: Non-printable character rejection parity

The DSL front-ends SHALL keep format-correct behavior for route documents
whose raw text contains characters outside the YAML printable set: the JSON
front-end SHALL accept such a document when it is JSON-valid, and the YAML
front-end SHALL reject it with a format-annotated error.

#### Scenario: raw DEL byte in a JSON-valid document

- Given a routes document that serde_json accepts and whose raw text contains
  U+007F
- When the document is parsed through the JSON front-end
- Then parsing succeeds
- When the document is parsed through the YAML front-end
- Then parsing fails with an error prefixed `YAML DSL error:`

#### Scenario: escaped DEL stays strict-parity

- Given a routes document that carries DEL only in escaped form (the six ASCII
  bytes `\u007f`) and contains no raw non-printable character
- When the document is parsed through both front-ends
- Then both front-ends succeed and produce equal route steps

### Requirement: dsl_parity oracle carve-out for the non-printable class

The dsl_parity fuzz oracle SHALL treat a YAML rejection of a JSON-valid
document as expected behavior when the raw document contains characters
outside the YAML printable set, and SHALL panic on every other YAML rejection.

#### Scenario: minimized assurance input does not panic

- Given the minimized document from assurance run 33984285881 containing a raw
  U+007F inside a JSON string
- When the dsl_parity harness consumes it
- Then the harness asserts the YAML front-end rejection and returns without
  panic

#### Scenario: printable rejection still panics

- Given a document that serde_json accepts, whose raw text is fully printable,
  and that the YAML front-end rejects
- When the dsl_parity harness consumes it
- Then the harness panics with `parity divergence: yaml rejects json-valid
  document`

### Requirement: Env-lookup-injected route discovery

Route discovery SHALL resolve `${env:}` placeholders through the injected environment lookup, applying interpolation to parsed YAML string keys and string leaves only, and only where the scalar text contains a placeholder or escape token. Interpolated leaves SHALL resolve as string scalars (numeric-looking results keep string typing — the camel-config leaf-interpolation precedent), and discovery SHALL track which leaves were whole-scalar substituted tokens (provenance) so the loader-layer typed probe can coerce integer positions after a failed typed parse. For documents the tree walk processes, comment content SHALL never be interpolated and SHALL never fail resolution. The escape grammar (`$${env:X}`, `$$`) SHALL keep raw-splice semantics inside each string. If the raw text cannot be parsed as YAML by the same parser discovery hands off to, or the parsed tree contains tagged nodes, discovery SHALL fall back to whole-text raw interpolation with legacy semantics (including legacy comment sensitivity for those documents; the typed probe does not apply on the fallback path).

#### Scenario: numeric-looking interpolation result stays a string

- **GIVEN** a route value `port: ${env:PORT}` with `PORT` resolving to `8080`
- **WHEN** discovery interpolates the document
- **THEN** the leaf parses back as the string `"8080"`, not a number

#### Scenario: integer-typed step field with default loads through the typed probe

- **GIVEN** a route step `throttle: {max_requests: ${env:DISC_LIMIT:-2}}`
- **WHEN** discovery interpolates the document with `DISC_LIMIT` unset and
  loads the routes
- **THEN** the route compiles with `max_requests == 2` — pass-1 typing keeps
  the leaf a string, the typed parse fails, and the probe coerces the
  provenance leaf to the integer `2`

#### Scenario: integer-typed step field honors the injected lookup

- **GIVEN** a route step `throttle: {max_requests: ${env:DISC_LIMIT:-2}}`
  and an injected lookup returning `Some("5")` for `DISC_LIMIT`
- **WHEN** discovery runs through the env-injected entry
- **THEN** the route compiles with `max_requests == 5`

#### Scenario: placeholders in comments do not fail resolution

- **GIVEN** a route file containing `${env:MISSING}` inside a YAML comment and no default
- **WHEN** discovery interpolates with a lookup that does not define `MISSING`
- **THEN** the document loads and the comment content is ignored

#### Scenario: quoted hash survives interpolation

- **GIVEN** a route value containing a quoted `#` character
- **WHEN** discovery interpolates the document
- **THEN** the value keeps its `#` (tree-walk interpolation, not comment stripping)

#### Scenario: block scalar content interpolates as a value

- **GIVEN** a literal block scalar whose content contains `${env:X}`
- **WHEN** discovery interpolates with `X` defined
- **THEN** the placeholder resolves inside the block content, matching raw-splice behavior
#### Scenario: injected lookup resolves placeholders

- **GIVEN** a route file containing `from: direct:${env:TIER_ONLY}` and an
  injected lookup that maps `TIER_ONLY` to `start`
- **WHEN** discovery runs through the env-injected entry
- **THEN** the route compiles with the `direct:start` endpoint

#### Scenario: process environment is not consulted

- **GIVEN** a route file containing `${env:PROC_ONLY}`, a process
  environment that defines `PROC_ONLY`, and an injected lookup that
  returns `None` for `PROC_ONLY`
- **WHEN** discovery runs through the env-injected entry
- **THEN** discovery fails with the environment error naming `PROC_ONLY`
  and the file path, without reading the process environment

#### Scenario: templates materialize through the injected entry

- **GIVEN** a route file declaring one template and two templated routes,
  and an injected lookup resolving every placeholder the file uses
- **WHEN** discovery runs through the env-injected entry with a threshold
  and a security compile context
- **THEN** both templated routes materialize and compile with the given
  threshold and security context, identical to the process-environment
  entry over the same file after equivalent interpolation

#### Scenario: JSON route files never re-infer integer placeholders

- **GIVEN** a JSON route file containing an integer-typed field whose value is
  the string `"${env:J_LIMIT:-2}"`
- **WHEN** discovery loads it
- **THEN** loading fails with the type error — JSON has no plain-scalar
  re-inference and this failed before 0.42.0 as well (non-goal, not a
  regression)

### Requirement: Route file loading interpolates env placeholders with tree-walk-first semantics

`camel_dsl::load_from_file` MUST resolve `${env:NAME:-default}` placeholders using the
same strategy as discovery's YAML arm (`interpolate_for_parse`): parse-tree
interpolation first (`interpolate_env_tree` — comments are never interpolated, and an
interpolated leaf keeps STRING typing per the wave-E canon), falling back to legacy
whole-text interpolation (`interpolate_env_with`) when the document does not survive
the YAML round-trip. The default-only lookup MUST NOT read the process environment. An
injectable variant (`load_from_file_with_env`) MUST accept an explicit lookup for
callers that need one. An unset variable without default referenced from a value
position MUST fail with an error naming the variable (wording mirrors
`DiscoveryError::Env`).

On typed-parse failure of the interpolated document, the loader MUST run a
typed probe over the interpolated tree: candidate leaves — those under the
`routes` array whose authored scalar was exactly one whole-scalar
`${env:...}` token (tracked as provenance by the tree walk) and whose
substituted value is a clean integer (lexical form `-?(0|[1-9][0-9]*)`,
parsing as i64 or u64) — are coerced to
numbers in copies of the tree, subsets tried smallest-first in document
order, and the copy re-parsed with the same typed parser. The first —
smallest — subset that parses wins: every parsing subset must coerce all
integer-typed positions, so the smallest parsing subset is unique and
contains exactly those positions (polymorphic supersets parse too, but the
size-first search never returns them); if none does, the loader MUST
return the pass-1 error.
The probe MUST NOT run when pass 1 parses, on the legacy-fallback path, or
for documents whose candidates exceed the probe cap (they keep the pass-1
error). Candidates are collected ONLY under the `routes` array — REST
blocks, route templates, and every other subtree keep today's semantics.
Positions carrying substituted values keep today's semantics even in mixed
documents: strict string-typed positions reject an integer outright, and
polymorphic positions (`set_header` value wraps a JSON value) stay
string-valued because the size-first search returns the unique minimal
parsing subset.
Unsigned bounds and narrowing are enforced by the real typed parse, not by
the coercion.

#### Scenario: string-typed field with default interpolates

- **Given** a route file containing a `set_header` step with value
  `${env:RC_T:-hello}`
- **When** `load_from_file` parses the file
- **Then** loading succeeds and the header value equals `"hello"`

#### Scenario: integer-typed field with default loads via the typed probe

- **Given** a route file containing a route step
  `throttle: {max_requests: ${env:MY_LIMIT:-2}}`
- **When** `load_from_file` parses the file
- **Then** loading succeeds with `max_requests == 2` — the provenance leaf
  coerces and the typed parse accepts it

#### Scenario: integer-typed field with default fails with type mismatch (boot parity)

Supersession note: before the typed probe, every env-substituted default at
an integer position failed this way. Defaults that parse as a whole integer
now load — see the preceding scenario. The failure surface that remains:

- **Given** a route file containing a route step
  `throttle: {max_requests: ${env:MY_LIMIT:-abc}}`
- **When** `load_from_file` parses the file
- **Then** loading fails with today's type-mismatch error, matching
  discovery and `camel run` behavior exactly (boot parity)

#### Scenario: integer-typed field honors an explicit lookup value

- **Given** a route file containing a route step
  `throttle: {max_requests: ${env:MY_LIMIT:-2}}`
- **When** `load_from_file_with_env` parses the file with an injected lookup
  returning `Some("5")` for `MY_LIMIT`
- **Then** loading succeeds with `max_requests == 5`

#### Scenario: mixed document keeps string semantics and coerces the integer

- **Given** a route file containing, in the same route, a
  `set_header` step with value `${env:RC_H:-123}` (a polymorphic JSON
  position) and a `throttle` step with `max_requests: ${env:RC_L:-2}`
- **When** `load_from_file` parses the file
- **Then** loading succeeds, the header value equals the string `"123"`,
  and `max_requests == 2` — the returned minimal subset contains exactly
  the strict integer position, so the polymorphic leaf stays a string

#### Scenario: mixed document in the opposite order behaves identically

- **Given** the same mixed document with the `throttle` step placed before
  the `set_header` step
- **When** `load_from_file` parses the file
- **Then** loading succeeds with `max_requests == 2` and the header value
  equals the string `"123"` — the result is independent of document order

#### Scenario: beyond the probe cap keeps today's error

- **Given** a route file whose integer-typed positions carry more
  placeholder candidates than the probe cap (more than eight)
- **When** `load_from_file` parses the file
- **Then** loading fails with today's pass-1 error — the probe is bounded
  by design

#### Scenario: string-typed field with numeric-looking default stays a string

- **Given** a route file containing a `set_header` step with value
  `${env:RC_NUM:-123}` and no integer-typed placeholder
- **When** `load_from_file` parses the file
- **Then** loading succeeds and the header value equals the string `"123"`
  (mirror case; pass 1 parses, so the probe never runs)

#### Scenario: embedded-token leaf at an integer position stays rejected

- **Given** a route file containing a route step
  `throttle: {max_requests: p-${env:RC_N:-2}}`
- **When** `load_from_file` parses the file
- **Then** loading fails with today's type error — only whole-scalar
  placeholder leaves are probe candidates

#### Scenario: non-integer default at an integer position keeps today's error

- **Given** a route file containing a route step
  `throttle: {max_requests: ${env:RC_J:-notanumber}}`
- **When** `load_from_file` parses the file
- **Then** loading fails with today's type error — the value is not a clean
  integer, so no candidate exists

#### Scenario: leading-zero default at an integer position keeps today's error

- **Given** a route file containing a route step
  `throttle: {max_requests: ${env:RC_Z:-007}}`
- **When** `load_from_file` parses the file
- **Then** loading fails with today's type error — leading-zero values are
  not clean integers (YAML 1.1 octal ambiguity)

#### Scenario: negative default at an unsigned position keeps today's error

- **Given** a route file containing a route step
  `throttle: {max_requests: ${env:RC_NEG:--2}}`
- **When** `load_from_file` parses the file
- **Then** loading fails with today's type error — the coerced `-2` fails
  the `usize` typed parse, so no subset succeeds

#### Scenario: overflowing default at an integer position keeps today's error

- **Given** a route file containing a route step
  `throttle: {max_requests: ${env:RC_BIG:-99999999999999999999999}}`
- **When** `load_from_file` parses the file
- **Then** loading fails with today's type error — the value parses as
  neither i64 nor u64

#### Scenario: unset variable without default errors naming the variable

- **Given** a route file containing a `set_header` step with value
  `${env:UNSET_NO_DEF}` and no ambient value
- **When** `load_from_file` parses the file
- **Then** loading fails with an error naming `UNSET_NO_DEF` (mirroring
  `DiscoveryError::Env` wording), not a serde "did not match" error

#### Scenario: ambient environment is ignored by the default path

- **Given** a route file containing a `set_header` step with value
  `${env:AMBIENT_VAR:-hello}` and ambient `AMBIENT_VAR=goodbye`
- **When** `load_from_file` (no explicit lookup) parses the file
- **Then** the header value resolves to `"hello"` — the default-only path
  never consults ambient values

#### Scenario: explicit lookup is the sole injection point for ambient values

- **Given** a route file containing a `set_header` step with value
  `${env:AMBIENT_VAR:-hello}`
- **When** `load_from_file_with_env` parses the file with an injected lookup returning
  `Some("goodbye")`
- **Then** the header value resolves to `"goodbye"` — ambient values enter only through the
  explicit lookup (no process-env mutation in tests)

#### Scenario: commented placeholder is harmless with or without default

- **Given** a route file whose YAML comment contains `${env:RC_C}` (no default) and
  whose body carries only literal values
- **When** `load_from_file` parses the file
- **Then** loading succeeds — the tree walk never interpolates comments

#### Scenario: round-trip-fragile document fails with the parse error, not the env error

- **Given** a route file using a YAML construct the tree walk cannot round-trip
  (e.g. a tagged node)
- **When** `load_from_file` parses the file
- **Then** the failure is the document's own parse/deserialization error under either
  strategy — the interpolation-layer fallback is wave-E machinery tested at that layer;
  no placeholder-env wording appears for an otherwise-resolvable document, and the
  typed probe does not run on the fallback path

### Requirement: on_exceptions wildcard clause

A declarative `error_handler.on_exceptions` clause with `kind: "*"` SHALL
match every `CamelError` variant. The wildcard SHALL combine with
`message_contains` by conjunction (both must hold). Clause evaluation SHALL
keep first-match-wins order, so a wildcard clause SHALL only receive errors
that no earlier clause matched. All clause features (`handled`, `continued`,
`handled_by`, `retry`, `steps`) SHALL behave with the wildcard exactly as
with a specific kind. `handled_by` is a clause-level field; the `retry`
block carries only redelivery parameters and rejects unknown fields. The
wildcard SHALL also match `CamelError::Business`: a wildcard clause catches
business errors like any other variant, and the business global policy (no
declarative redelivery, breaker success, default dead-letter bypass) applies
to those matches exactly as to specific-kind matches (owner decision
2026-11-12).

#### Scenario: wildcard matches every error kind

- **Given** a route with `error_handler.on_exceptions: [{kind: "*", handled:
  true, handled_by: "direct:shaper"}]`
- **When** a route step fails with `ValidationError("schema mismatch")`, and
  a second request's step fails with `ProcessorError("boom")`
- **Then** in both cases the `direct:shaper` handler route runs and its
  output exchange is the final result (error cleared, pipeline
  `Completed`)

#### Scenario: wildcard with handled true owns the full HTTP response

- **Given** an HTTP consumer route with the wildcard clause above and a
  handler route that sets body to `"shaped"`, sets the string-valued header
  `X-Custom: "yes"`, and sets `CamelHttpResponseCode: 422`
- **When** the route's validator step fails with `ValidationError`
- **Then** the HTTP response has status 422, body `"shaped"`, and the
  `X-Custom` header with value `"yes"`

#### Scenario: specific clause takes precedence over wildcard

- **Given** a route whose first clause is `kind: "Io", continued: true` and
  second clause is `kind: "*", handled: true, handled_by:
  "direct:shaper"`, where the route continues (after the handled error)
  to a step that writes `"recovered"` into the body
- **When** a step fails with `Io("disk")`
- **Then** the route continues to the next step and the final body is
  `"recovered"`, and the `direct:shaper` endpoint receives no exchange
- **When** a step fails with `ValidationError("schema mismatch")`
- **Then** the wildcard clause runs `direct:shaper` and its output is the
  final result

#### Scenario: wildcard narrowed by message_contains

- **Given** a route whose first clause is `kind: "*", message_contains:
  "timeout", handled: true, handled_by: "direct:timeout-shaper"`
  and second clause is `kind: "*", handled: true, handled_by:
  "direct:generic-shaper"`
- **When** a step fails with `Io("connection timeout")`
- **Then** the first clause matches and `direct:timeout-shaper` output is
  the final result, and `direct:generic-shaper` receives no exchange
- **When** a step fails with `Io("disk full")`
- **Then** the first clause does not match, `direct:generic-shaper` runs
  and its output is the final result

#### Scenario: wildcard compiles from the JSON route format

- **Given** a JSON route definition with `error_handler.on_exceptions` containing
  `{"kind": "*", "handled": true, "handled_by": "direct:shaper"}`
- **When** the JSON route compiles
- **Then** compilation succeeds and the resulting policy matches a
  `ValidationError` and a `ProcessorError`

#### Scenario: unknown kind still rejected

- **Given** an `on_exceptions` clause with `kind: "NoSuchKind"`
- **When** the route compiles
- **Then** compilation fails with the existing unknown-kind error, and
  `"*"` is the only newly accepted kind value

#### Scenario: wildcard matches a business error under the global policy

- **Given** a route with `error_handler.on_exceptions: [{kind: "*", handled:
  true, handled_by: "direct:shaper"}]` and a route-level dead-letter channel
- **When** a step fails with `Business { code: "X", kind: "failed", .. }`
- **Then** the wildcard clause matches, `direct:shaper` output is the final
  result, and no declarative redelivery occurs — the business global policy
  applies to the wildcard match exactly as to specific matches

### Requirement: OpenAPI generation interpolates env placeholders with tree-walk-first semantics

`camel openapi generate` MUST resolve `${env:NAME:-default}` placeholders in
`rest:` blocks using the same strategy as the route loader
(`load_from_file_with_env`): tree-walk-first interpolation
(`interpolate_yaml_source` — comments are never interpolated, and an
interpolated leaf keeps STRING typing per the wave-E canon) for YAML inputs,
falling back to legacy whole-text interpolation when the document does not
survive the YAML round-trip; JSON inputs use the legacy whole-text splice
(mirroring discovery's `interpolate_for_parse` non-YAML arm). The default
path MUST use the default-only lookup (never the process environment). An
unset variable without default referenced from a value position MUST fail
with an error naming the variable (wording mirrors the loader's). Route file
reads MUST honor the shared route-file size cap.

#### Scenario: string-typed field with default resolves to a concrete value

- **Given** a route file whose `rest:` block carries `host: ${env:HOST:-0.0.0.0}`
- **When** `camel openapi generate` runs on the file
- **Then** generation succeeds and the emitted `servers` entry is
  `http://0.0.0.0:<port>` — no literal `${env:...}` token appears anywhere in
  the document

#### Scenario: integer-typed field with placeholder fails with type mismatch

- **Given** a route file whose `rest:` block carries `port: ${env:PORT:-8080}`
- **When** `camel openapi generate` runs on the file
- **Then** generation fails — the substituted leaf keeps string typing, so
  `port` does not deserialize into `u16`, matching discovery/`camel run`/
  loader behavior exactly (boot parity)

#### Scenario: unset variable without default errors naming the variable

- **Given** a route file whose `rest:` block carries `host: ${env:REST_HOST}`
  with no default and no ambient value
- **When** `camel openapi generate` runs on the file
- **Then** generation fails with an error naming `REST_HOST` (mirroring the
  loader's environment-variable wording), not a serde "did not match" error

#### Scenario: free-Value position resolves through the same interpolation

- **Given** a route file whose operation `request_schema` carries
  `type: ${env:T:-string}` inside a property
- **When** `camel openapi generate` runs on the file
- **Then** generation succeeds and the emitted schema property reads
  `"type": "string"` — interpolation runs before the schema becomes a JSON
  value

#### Scenario: ambient process environment is never consulted

- **Given** a route file carrying `host: ${env:AMBIENT_HOST:-0.0.0.0}` and a
  process environment that defines `AMBIENT_HOST=evil`
- **When** `camel openapi generate` runs on the file
- **Then** the emitted server URL uses `0.0.0.0` — the default-only path
  never reads ambient values

#### Scenario: escape sequences stay literal

- **Given** a route file whose `rest:` block carries a string field set to
  `$${env:KEEP:-x}` or containing `$$`
- **When** `camel openapi generate` runs on the file
- **Then** the emitted document contains the literal text `${env:KEEP:-x}`
  (one `$` stripped) or a single `$` respectively — escapes never resolve

#### Scenario: placeholders in comments never fail resolution

- **Given** a YAML route file containing `${env:MISSING}` inside a YAML
  comment and `rest:` blocks with only literal or defaulted values
- **When** `camel openapi generate` runs on the file
- **Then** generation succeeds — the tree walk never interpolates comments

#### Scenario: JSON input follows splice parity

- **Given** the same rest-block inputs expressed as a `.json` route file
  (string-typed field with default; integer-typed field with placeholder;
  no-default token)
- **When** `camel openapi generate` runs on the file
- **Then** outcomes match the YAML arm: the string default resolves to a
  concrete value, the integer position fails deserialization, and the
  no-default token fails naming the variable

#### Scenario: oversized route file is rejected

- **Given** a route file larger than the shared route-file size cap
- **When** `camel openapi generate` runs on the file
- **Then** generation fails with the same size-cap error the route loader
  produces, instead of reading an unbounded document

### Requirement: on_exceptions exception-kind vocabulary coverage

The `error_handler.on_exceptions` kind vocabulary SHALL include every
`CamelError` variant that is raised during data-plane pipeline execution
and reaches the configured route error handler. Specifically,
`UnsupportedMediaType` (415-class, raised by the media negotiation gate),
`NotAcceptable` (406-class, same gate), and `ProcessorErrorWithSource`
(raised by source-carrying producers such as bean, exec, surrealdb) SHALL
be accepted kind values matching their own variants structurally. Variants
raised only at startup fail-fast (`ConfigValidation`, `EndpointUri`) SHALL
be documented as intentionally unmatchable and SHALL remain rejected as
unknown kinds. A test SHALL pin the current variant inventory: every
enumerated `CamelError` variant SHALL be classified as matchable,
intentionally unmatchable, or deferred-pending-decision, so vocabulary and
classification stay consistent.

`InvalidUri` SHALL remain an accepted, matchable kind, and the asymmetry
with `EndpointUri` SHALL be documented as deliberate. `EndpointUri` is
raised only by endpoint-URI construction and merge at YAML parse and route
assembly (startup fail-fast), so it can never reach a route error handler.
`InvalidUri` is raised by URI/parameter parsing at endpoint build and
consumer creation (startup fail-fast windows) AND at runtime by
producer-side rejections: the audited built-in example is the Redis
component, which rejects a producer-side `command=XREADGROUP` endpoint
with `CamelError::InvalidUri` on the first exchange (the URI parses and
the producer is created successfully at startup; the rejection happens
per exchange, after connection checkout, and propagates unchanged to the
route error handler). The public `Processor` contract permits any
producer to surface `CamelError` variants at exchange time, so runtime
sources are not limited to this example. The vocabulary doc comment and
the classification guard test SHALL record this runtime raise path and
state that `InvalidUri` is deliberately excluded from the
startup-unmatchable set; a `camel-component-redis` test SHALL pin the
runtime raise.

The source-preserving endpoint-creation failure
(`EndpointCreationFailedWithSource`) SHALL be matched by the existing
`EndpointCreationFailed` kind value: that kind value denotes the
endpoint-creation failure family, so existing catch clauses keep catching
endpoint-creation failures when a producer migrates to the
source-preserving variant. This compatibility grouping is an intentional
exception to the variant-exact `ProcessorErrorWithSource` precedent (which
matches only its own kind value and is NOT matched by `ProcessorError`);
the exception exists because endpoint-creation catch clauses predate the
variant split and must not silently stop firing. No distinct
`EndpointCreationFailedWithSource` kind value SHALL exist. The inventory
guard test SHALL classify the variant as grouped under
`EndpointCreationFailed`.

#### Scenario: UnsupportedMediaType is matchable

- **GIVEN** an `on_exceptions` clause with `kind: "UnsupportedMediaType"`
- **WHEN** the route compiles and a step fails with
  `CamelError::UnsupportedMediaType { consumed, declared }`
- **THEN** the clause matches that error, and it does not match an
  unrelated variant such as `ValidationError`

#### Scenario: NotAcceptable is matchable

- **GIVEN** an `on_exceptions` clause with `kind: "NotAcceptable"`
- **WHEN** the route compiles and a step fails with
  `CamelError::NotAcceptable { accept, produced }`
- **THEN** the clause matches that error, and it does not match an
  unrelated variant such as `ValidationError`

#### Scenario: ProcessorErrorWithSource is matchable and distinct from the ProcessorError alias

- **GIVEN** an `on_exceptions` clause with `kind: "ProcessorErrorWithSource"`
- **WHEN** the route compiles and a step fails with
  `CamelError::ProcessorErrorWithSource(msg, source)`
- **THEN** the clause matches that error
- **WHEN** a clause with `kind: "ProcessorError"` is evaluated against the
  same error
- **THEN** it does not match, because `variant_name()` aliasing to
  `"ProcessorError"` (doTry catch-by-variant compat) does not extend to
  structural `on_exceptions` matching

#### Scenario: EndpointCreationFailed kind matches both endpoint-creation variants

- **GIVEN** an `on_exceptions` clause with `kind: "EndpointCreationFailed"`
- **WHEN** the clause is evaluated against a plain
  `CamelError::EndpointCreationFailed(d)` and against a
  `CamelError::EndpointCreationFailedWithSource(d, source)`
- **THEN** the clause matches both errors (compatibility grouping — the
  kind value denotes the endpoint-creation failure family)

#### Scenario: no distinct EndpointCreationFailedWithSource kind value

- **GIVEN** an `on_exceptions` clause with
  `kind: "EndpointCreationFailedWithSource"`
- **WHEN** the route compiles
- **THEN** compilation fails with the unknown-kind error listing the
  supported kinds

#### Scenario: intentionally unmatchable kinds stay rejected

- **GIVEN** `on_exceptions` clauses with `kind: "ConfigValidation"`,
  `kind: "EndpointUri"`, or `kind: "TemplateReload"`
- **WHEN** the route compiles
- **THEN** compilation fails with the unknown-kind error listing the
  supported kinds

#### Scenario: InvalidUri kind matches a producer-side command rejection

- **GIVEN** a route with
  `to: redis://127.0.0.1:6379?command=XREADGROUP&key=s1&group=g&consumer=c&count=10&block=100`
  and an `error_handler.on_exceptions` clause with
  `kind: "InvalidUri", handled: true`
- **WHEN** the route starts (the URI parses and producer creation
  succeeds), the Redis producer checks out a healthy connection, and the
  first exchange is dispatched to the producer
- **THEN** the dispatch raises `CamelError::InvalidUri` (the
  consumer-only-command rejection) after checkout, and the `InvalidUri`
  clause matches it, proving the kind is live at runtime

#### Scenario: vocabulary-variant guard test pins the classification inventory

- **GIVEN** the classification test table enumerating every `CamelError`
  variant as matchable, intentionally unmatchable, or
  deferred-pending-decision
- **WHEN** the vocabulary changes without a matching classification entry,
  or a table entry claims matchability for a kind absent from the
  vocabulary
- **THEN** the guard test fails, so the table and the vocabulary stay
  consistent for the enumerated inventory; keeping the inventory itself
  current for newly added variants is a reviewed manual step anchored by
  the camel-api exhaustive `variant_name` test

#### Scenario: inventory guard classifies the grouped endpoint-creation variant

- **GIVEN** the classification test table enumerating every `CamelError`
  variant
- **WHEN** the `EndpointCreationFailedWithSource` variant is checked
- **THEN** the table classifies it as grouped under the
  `EndpointCreationFailed` kind value, so a future variant added without
  a classification entry fails the guard

### Requirement: Typed probe coerces boolean positions in route documents

On typed-parse failure of an interpolated route document, the loader's typed
probe MUST treat a provenance leaf under the `routes` array whose substituted
value is exactly the text `true` or `false` (the clean boolean lexical gate —
no other spelling: no case folding, no surrounding whitespace, no `1`/`0`, no
`yes`/`no`) as a boolean candidate and coerce it to a YAML boolean. Boolean
candidates share the integer candidates' search unchanged: one bounded cap (a
document whose combined candidates exceed eight keeps the pass-1 error), the
same smallest-first document order, the same QUIET-parser oracle; the first
subset that parses wins, and if none does, the loader MUST return the pass-1
error. Coercion stays provenance-gated: a literal quoted `"true"` at a
boolean-typed route position is never a candidate and keeps failing, and a
string or polymorphic position whose placeholder resolves to `true` parses on
the first pass and keeps its string value. The logging-replay contract is
unchanged: speculative attempts stay quiet and the final failure replays
exactly once.

#### Scenario: boolean-typed route field with default loads via the typed probe

- **GIVEN** a route file with route-level `auto_startup: ${env:RC_AUTO:-false}`
- **WHEN** `load_from_file` parses the file
- **THEN** loading succeeds with `auto_startup == false` — the provenance leaf
  coerces and the typed parse accepts it

#### Scenario: boolean-typed route field honors an explicit lookup value

- **GIVEN** a route file with route-level `auto_startup: ${env:RC_AUTO:-false}`
- **WHEN** `load_from_file_with_env` parses the file with an injected lookup
  returning `Some("true")` for `RC_AUTO`
- **THEN** loading succeeds with `auto_startup == true`

#### Scenario: literal quoted boolean at a boolean position stays rejected

- **GIVEN** a route file with route-level `auto_startup: "true"` (no
  placeholder token)
- **WHEN** `load_from_file` parses the file
- **THEN** loading fails with the pass-1 error — no token, so the leaf is
  never a candidate

#### Scenario: string position resolving to true stays a string

- **GIVEN** a route file containing a `set_header` step with value
  `${env:RC_STR:-true}` and no boolean-typed placeholder
- **WHEN** `load_from_file` parses the file
- **THEN** loading succeeds and the header value equals the string `"true"`
  (mirror case; pass 1 parses, so the probe never runs)

#### Scenario: out-of-set placeholder value at a boolean position keeps today's error

- **GIVEN** a route file with `auto_startup: ${env:RC_B:-yes}` (likewise for
  defaults `TRUE`, `1`, and `true ` with trailing space)
- **WHEN** `load_from_file` parses the file
- **THEN** loading fails with the pass-1 error — none of these is a clean
  boolean; the variable is named only by the existing unresolved-variable
  error path, which fires before any probe

#### Scenario: mixed candidates beyond the probe cap keep today's error

- **GIVEN** a route document with eight boolean candidates and one integer
  candidate (nine combined, over the cap)
- **WHEN** `load_from_file` parses the file
- **THEN** loading fails with the pass-1 error — boolean candidates count
  against the same cap as integers

### Requirement: throw step raises a business error

The declarative DSL (YAML and JSON route formats) SHALL accept a `throw` step
with fields `code` (required), `kind` (optional, default `"failed"`), `message`
(optional Simple template, default the `code` value), and `data` (optional
mapping interpolated at runtime). `code` and `kind` SHALL be literal strings —
never templates — and SHALL be non-blank after trimming; a blank or absent
`code` and an explicitly blank `kind` SHALL fail at load time with a typed
error. `kind` values SHOULD use the kebab-case business kind vocabulary
(`invalid-argument`, `conflict`, `not-found`, `forbidden`, `failed`) that the
built-in HTTP default kind map recognizes; the value itself stays a free
string. `message` resolves through the same expression path as `set_header`
(`ValueSourceDef`). `data` SHALL be an object mapping; its string leaves are
Simple templates evaluated at runtime against the current exchange, its
non-string leaves (numbers, booleans, null) pass through unchanged, and nested
objects and arrays interpolate recursively; the resolved document SHALL be a
JSON value. Compile-time (load) validation covers the structure: blank
`code`/`kind` and a non-object `data`. Runtime evaluation failures of the
`message` or `data` templates SHALL fail the step with a typed error at
exchange time, per the language evaluation-error rule
(`language-value-boundary`); they SHALL NOT fail at load time. The step SHALL
compile to the late-bound carrier `BuilderStep::DeclarativeThrow` (the
`BuilderStep::DeclarativeSetHeader` precedent) resolved by the core step
compiler, and return
`Err(CamelError::Business { code, kind, message, data })`. The `data` payload
is diagnostics-only: it SHALL NOT be written to the exchange body or to any
exchange property.

#### Scenario: throw raises the business error with resolved templates

- **GIVEN** a route step
  `- throw: { code: "ORDER_NOT_FOUND", kind: "not-found", message: "Order ${header.id} not found", data: { orderId: "${header.id}" } }`
  with header `id` set to `"A-1"`
- **WHEN** the step executes
- **THEN** the step fails with `Business { code: "ORDER_NOT_FOUND", kind: "not-found", message: "Order A-1 not found", data: {"orderId": "A-1"} }`

#### Scenario: defaults apply when kind and message are absent

- **GIVEN** a route step `- throw: { code: "STOCK_LOW" }`
- **WHEN** the step executes
- **THEN** the raised error carries `kind: "failed"` and `message: "STOCK_LOW"`

#### Scenario: blank or missing code fails at load time

- **GIVEN** a route document with `- throw: { code: "  " }` and, in a second
  document, a `throw` step with no `code` field
- **WHEN** each route loads
- **THEN** loading fails with a typed error naming the blank or missing `code`

#### Scenario: non-object data fails at load time

- **GIVEN** a route step whose `data` is a string or an array instead of an object
- **WHEN** the route loads
- **THEN** loading fails with a typed error naming the `data` field type

#### Scenario: nested data with quotes and non-string leaves resolves at runtime

- **GIVEN** a route step whose `data` is
  `{ order: { id: "${header.id}", note: "say \"hi\"" }, attempts: 3, priority: true }`
  with header `id` set to `A"1`
- **WHEN** the step executes
- **THEN** the raised error's `data` equals
  `{"order": {"id": "A\"1", "note": "say \"hi\""}, "attempts": 3, "priority": true}`

#### Scenario: failed coercion in a data leaf fails the step at runtime

- **GIVEN** a route step whose `data` leaf is `"${int(header.absent)}"` with no
  `absent` header set
- **WHEN** the step executes
- **THEN** the step fails with a typed evaluation error at exchange time — the
  route still loaded, and no business error is raised; a plain
  `"${header.absent}"` leaf would resolve to null per the canonical
  absent-header rule and would not fail

#### Scenario: throw compiles from the JSON route format

- **GIVEN** a JSON route definition with a `throw` step carrying `code` and `kind`
- **WHEN** the route compiles
- **THEN** compilation succeeds and the step raises the same business error at runtime

### Requirement: Business joins the exception-kind vocabulary

The `on_exceptions` kind vocabulary SHALL accept `Business` as a kind value
matching only `CamelError::Business` errors, per the existing vocabulary rule
("on_exceptions exception-kind vocabulary coverage": every data-plane variant is
matchable). The vocabulary-variant guard table SHALL classify the `Business`
variant as matchable under the `Business` kind value. `business_kind` payload
matching lives in the clause fields, not in the `kind` vocabulary: `kind`
continues to name variants only. Extending `on_exceptions` clauses with a
`business_kind` payload matcher is deferred to the phase-3 `errors:` catalog
(owner decision 2026-11-12).

#### Scenario: kind Business is accepted and matches only business errors

- **GIVEN** an `on_exceptions` clause `[{kind: "Business", handled: true}]`
- **WHEN** a step fails with `Business { .. }`
- **THEN** the clause matches and handles the error
- **WHEN** a step fails with `ValidationError("bad")`
- **THEN** the clause does not match

### Requirement: Script file source on expression objects

Every DSL expression object (the `script` step, `filter`/`when` predicate
blocks, `loop-while` expressions, and value-source expressions) SHALL accept
`source_file` as an alternative to the inline `source` pair, and SHALL define
exactly one source form **among the forms that position accepts**: the
predicate blocks, `loop-while`, and value-source positions accept
`language`+`source`, `source_file` (with optional `language`), and the inline
shorthand fields `simple`, `rhai`, `jsonpath`, `xpath`, plus the newly added
`js` and `minijinja`; value-source positions additionally accept `value`;
the `script` step accepts `language`+`source`, `source_file`, and the newly
added `js` and `minijinja` (it does not take the other inline shorthands).
Setting both `source` and `source_file` SHALL fail with a named error naming
the expression context, and setting no source form SHALL fail with the
existing alternatives error extended to name `source_file`.

#### Scenario: source_file alone is accepted

- **GIVEN** a route file containing `script: { source_file: "hello.rhai" }`
  next to a non-empty `hello.rhai`
- **WHEN** the route file is loaded
- **THEN** the expression compiles with the file's verbatim contents as its
  source

#### Scenario: source and source_file together are rejected

- **GIVEN** an expression object with both `source` and `source_file` set
- **WHEN** the route file is loaded
- **THEN** load fails before any file IO, naming the expression context,
  both field names, and the resolved `source_file` path

#### Scenario: no source form is rejected

- **GIVEN** an expression object with neither `source` nor `source_file` nor
  a shorthand field
- **WHEN** the route file is loaded
- **THEN** load fails with the exactly-one alternatives error naming
  `source_file` as an accepted form

#### Scenario: shorthand field and source_file together are rejected

- **GIVEN** an expression object with `rhai` and `source_file` both set
- **WHEN** the route file is loaded
- **THEN** load fails because exactly two source forms are defined

#### Scenario: js shorthand and source_file together are rejected

- **GIVEN** an expression object with `js` and `source_file` both set
- **WHEN** the route file is loaded
- **THEN** load fails because exactly two source forms are defined

#### Scenario: minijinja shorthand and source_file together are rejected

- **GIVEN** an expression object with `minijinja` and `source_file` both set
- **WHEN** the route file is loaded
- **THEN** load fails because exactly two source forms are defined

#### Scenario: js and minijinja shorthands lower to their registered languages

- **GIVEN** a route file with `transform: { js: "body + '_processed'" }` and
  a route file with `transform: { minijinja: "{{ body }}-out" }`
- **WHEN** each route file is loaded
- **THEN** the first lowers to an expression with language `js` and source
  `body + '_processed'`, the second to language `minijinja` and source
  `{{ body }}-out`
- **AND** the same shorthand forms lower identically in the other
  resolver-covered positions — representative, not exhaustive:
  `set_body`, `set_header`, a `filter` predicate, `loop.while`,
  `split.expression`, and `log.message`

#### Scenario: script accepts the new shorthand keys

- **GIVEN** a route file with `script: { js: "exchange.id" }` and a route
  file with `script: { minijinja: "{{ body }}" }`
- **WHEN** each route file is loaded
- **THEN** each lowers to an expression with language `js` (respectively
  `minijinja`) and the authored source — parse and lowering only; script
  step execution keeps its existing mutating-expression requirement

#### Scenario: two new shorthand keys together violate the exactly-one rule

- **GIVEN** a value-source expression object with both `js` and `minijinja`
  set
- **WHEN** the route file is loaded
- **THEN** load fails with the exactly-one alternatives error

### Requirement: Language inference from script file extension

When `source_file` is set without `language`, the language SHALL be inferred
from the resolved file's extension: `.rhai` maps to `rhai`, `.js` to `js`,
`.jsonpath` to `jsonpath`, `.xpath` to `xpath`, and `.jinja` and `.jinja2`
to `minijinja`. An explicit `language:` SHALL always
win over inference. An unknown extension without `language:` SHALL fail with
a named error that includes the resolved path and the extension.

#### Scenario: extension infers the language

- **GIVEN** `script: { source_file: "scripts/enrich.rhai" }` with no
  `language:` field
- **WHEN** the route file is loaded
- **THEN** the expression compiles with language `rhai`

#### Scenario: explicit language wins over inference

- **GIVEN** `script: { language: simple, source_file: "notes.txt" }`
- **WHEN** the route file is loaded
- **THEN** the expression compiles with language `simple` and the file's
  contents, with no extension error

#### Scenario: unknown extension without language is a named error

- **GIVEN** `script: { source_file: "scripts/req.xyz" }` with no `language:`
- **WHEN** the route file is loaded
- **THEN** load fails with an error naming the resolved path and `xyz`

### Requirement: Script file resolution and loading

Relative `source_file` paths SHALL resolve against the directory of the
route file that references them (YAML and JSON). The Rust DSL file
constructor SHALL resolve relative paths against the process CWD. Absolute
paths SHALL be accepted unchanged. The file SHALL be read once at load time,
verbatim (no env interpolation or templating of contents), and a file whose
contents are empty after trimming SHALL be rejected. A missing or unreadable
file SHALL fail with a named error that includes the resolved absolute path.

#### Scenario: relative path resolves against the route file directory

- **GIVEN** `routes/routes.yaml` referencing `source_file: "scripts/x.rhai"`
  and the script at `routes/scripts/x.rhai`
- **WHEN** the route file is loaded
- **THEN** the resolved script path is `routes/scripts/x.rhai` and its
  contents are used as the source

#### Scenario: missing file names the resolved path

- **GIVEN** a route file referencing `source_file: "scripts/absent.rhai"`
- **WHEN** the route file is loaded
- **THEN** load fails with an error containing the resolved path
  `scripts/absent.rhai` joined under the route file's directory

#### Scenario: empty file is rejected

- **GIVEN** a route file referencing a script file that contains only
  whitespace
- **WHEN** the route file is loaded
- **THEN** load fails with a named error that includes the resolved path

#### Scenario: file contents are read verbatim

- **GIVEN** a script file containing `${env:SECRET}` inside its body
- **WHEN** the route file is loaded without that env var set
- **THEN** load succeeds and the expression source is the literal
  `${env:SECRET}` text (interpolation never reaches file contents)

#### Scenario: source_file inside a route template resolves after substitution

- **GIVEN** a route template defined in `templates/payment.yaml` whose steps
  contain an expression with `source_file: "{{script_name}}"`, and a route
  instance in `routes/orders.yaml` that instantiates the template with
  `script_name: fraud-check.rhai`
- **WHEN** the route set is loaded
- **THEN** the substituted path resolves against the template document's
  directory (`templates/fraud-check.rhai`), the resolved script registers as
  an instance dependency, and a subsequent edit to
  `templates/fraud-check.rhai` alone changes the instance's change-detection
  hash

### Requirement: Rust DSL file-based expression constructor

The Rust DSL SHALL provide `LanguageExpressionDef::file(path)` constructing
an expression from a file with the language inferred from the extension, and
`LanguageExpressionDef::file_with_language(path, language)` constructing one
with an explicit language. Both SHALL read the file at construction time,
apply the same empty-file and missing-file named errors as the DSL, and
resolve relative paths against the process CWD.

#### Scenario: file constructor infers the language

- **GIVEN** a non-empty `scripts/x.rhai` relative to the process CWD
- **WHEN** `LanguageExpressionDef::file("scripts/x.rhai")` is called
- **THEN** it returns an expression with language `rhai` and the file's
  contents

#### Scenario: file constructor fails closed on a missing file

- **GIVEN** no file at the given path
- **WHEN** `LanguageExpressionDef::file` is called
- **THEN** it returns a named error containing the resolved path

### Requirement: Script contents participate in reload change detection

Route discovery SHALL fold the contents of every referenced script file into
the route document's source hash, so a route set whose only change is a
referenced script file yields a different source hash and is reloaded
instead of skipped.

#### Scenario: script-only edit changes the source hash

- **GIVEN** a loaded route referencing `scripts/x.rhai`
- **WHEN** only `scripts/x.rhai` is edited and discovery runs again
- **THEN** the route's new source hash differs from the committed hash

### Requirement: Route-document destination URIs reject runtime template tokens

The route-document loaders (YAML, JSON, canonical JSON, and materialized route
templates) SHALL reject, at load time and fail-closed, a static destination URI
whose **URI location** — the text before the first `?` of the URI, if any —
carries a runtime-namespace template token. Query-parameter values are not
guarded: components own their per-exchange parameter evaluation (e.g. the file
component's `fileName`). The guarded steps are the static-destination set of
each document format, including nested step positions: `to`, `wire_tap`,
`enrich`, `poll_enrich`, the `on_miss` sub-pipeline of `cache`, and the
route-level `circuit_breaker.fallback` steps, in the declarative formats;
`to` and `wire_tap` in the canonical JSON format. A rejected token is:

- a `${…}` token (slot content trimmed of surrounding whitespace) whose
  namespace is `header`, `body`, `exchangeProperty`, `property` (the `property`
  alias resolves exchange properties in the simple dialect and is reported with
  the same class name), or `exception` (including `exception.message`,
  `exception.kind`, `exception.code`, `exception.business_kind`,
  `exception.data.*`), whether the namespace appears alone (`${body}`) or
  scoped (`${header.id}`); an unterminated `${namespace…` (no closing `}`) is
  classified the same way, to the end of the URI location;
- a mustache-style placeholder token `{{…}}` anywhere in the URI.

`${env:NAME}` and `${arg:NAME}` SHALL remain legal in a static destination URI:
they are load-time namespaces resolved by env interpolation before this check
(including the escaped literal forms `$${env:X}` and `$${arg:X}`). A URI whose
text merely contains `$` or a single `{` SHALL remain legal — the guard
classifies namespaces and placeholder pairs, it is not a substring ban. The
`routing_slip` and `recipient_list` steps SHALL remain legal with template
expressions in their own fields: they are the supported alternatives.

The error SHALL name the offending token, its token class, and both supported
alternatives (`routing_slip` for a single computed destination,
`recipient_list` for fan-out), with a per-step qualifier for the non-send
steps (`wire_tap` is a side send, `enrich`/`poll_enrich` merge the reply).
The error SHALL omit the URI field entirely — it SHALL NOT render the URI,
though token text (which is itself derived from the URI) is still subject to
the containment rule below. The URI field is dropped because the canonical
URL redactor cannot prove URI bytes safe: a `?` or `#` inside a token closes
the authority window before the `@`, so the credential prefix of an authority
URI survives the redacted render and its common prefix with the raw URI alike
(rc-gkuom; historical note: earlier revisions required the error to name the
offending URI, which leaked credential bytes for these shapes). The token
text is echoed only when BOTH gates pass: the canonical redaction of the URI
still contains it byte-for-byte, AND no `@` follows the token's first raw
occurrence in the URI — any later `@` may sit outside a masked authority
window, because a `/`, `?`, or `#` inside or before the token closes a
window early and leaves the apparent userinfo up to that `@` unmasked (a
token clipped at the introducer — e.g. `${header.secret-sentinel` — may
carry credential bytes that survive the render, and a token in a later
authority window behind a benign first one is equally exposed). When either
gate fails (a token can swallow following query values, e.g. an
`authPassword`, or precede an `@`) the token renders `[redacted]`. The
message keeps the failing step, the token
class, the per-step qualifier, and the remediation hint, so the author still
learns which step failed and why.

#### Scenario: header namespace in the to URI location is rejected

- **GIVEN** three route documents: one with
  `- to: "http://pbx/x/${header.id}"`, one with the whitespace form
  `- to: "http://pbx/x/${ header.id }"`, and one with the unterminated form
  `- to: "http://pbx/x/${header.id"`
- **WHEN** each route loads
- **THEN** each load fails naming the token, the `header` namespace
  class, and the alternatives `routing_slip` and `recipient_list`, with the
  URI field omitted

#### Scenario: body namespace in the to URI location is rejected

- **GIVEN** a route document with `- to: "seda:x/${body}"`
- **WHEN** the route loads
- **THEN** loading fails naming the `body` namespace class and the alternatives

#### Scenario: exchangeProperty namespace in the to URI location is rejected

- **GIVEN** a route document with `- to: "kafka:orders/${exchangeProperty.key}"`
- **WHEN** the route loads
- **THEN** loading fails naming the `exchangeProperty` namespace class and the
  alternatives

#### Scenario: property alias is rejected with the exchangeProperty class name

- **GIVEN** a route document with `- to: "kafka:orders/${property.key}"`
- **WHEN** the route loads
- **THEN** loading fails naming the token `${property.key}` with class
  `exchangeProperty` and the alternatives

#### Scenario: exception namespace in the to URI location is rejected

- **GIVEN** a route document with `- to: "kafka:dlq/${exception.message}"`
- **WHEN** the route loads
- **THEN** loading fails naming the `exception` namespace class and the
  alternatives

#### Scenario: mustache placeholder anywhere in the URI is rejected

- **GIVEN** a route document with `- to: "http://pbx/x/{{id}}"` outside a route
  template
- **WHEN** the route loads
- **THEN** loading fails naming the mustache placeholder token class
  (`mustache placeholder`) and the alternatives

#### Scenario: env namespace in to stays legal

- **GIVEN** a route document with `- to: "http://host:${env:PORT}/x"` and an
  injected env lookup that resolves `PORT`
- **WHEN** the route loads through the injected-lookup seam
- **THEN** the route loads

#### Scenario: arg namespace in to stays legal on the job path

- **GIVEN** a route document with `- to: "seda:x/${arg:NAME}"` and an arg
  lookup that resolves `NAME`, as the camel-cli job path substitutes
- **WHEN** the document interpolates with the arg lookup and then loads
- **THEN** the route loads

#### Scenario: escaped load-time namespaces stay legal

- **GIVEN** a route document with `- to: "seda:x/$${env:VAR}/$${arg:NAME}"`
- **WHEN** the route loads
- **THEN** the route loads with the literal `${env:VAR}` / `${arg:NAME}` text

#### Scenario: plain URI with bare dollar or single brace stays legal

- **GIVEN** a route document with `- to: "direct:a$b{c}"` and, in a second
  document, `- to: "seda:{single}"`
- **WHEN** each route loads
- **THEN** both routes load

#### Scenario: template token in a query-parameter value stays legal

- **GIVEN** a route document with
  `- to: "file:/tmp/out?fileName=${header.id}.txt"` (the file component
  evaluates `fileName` per exchange)
- **WHEN** the route loads
- **THEN** the route loads

#### Scenario: routing_slip keeps its template expression

- **GIVEN** a route document with
  `- routing_slip: { simple: "http://pbx/api/calls/${header.callId}" }`
- **WHEN** the route loads
- **THEN** the route loads

#### Scenario: recipient_list keeps its template expression

- **GIVEN** a route document with
  `- recipient_list: { simple: "seda:${header.queue}" }`
- **WHEN** the route loads
- **THEN** the route loads

#### Scenario: templated URI is rejected on the other declarative destination steps

- **GIVEN** three route documents whose `wire_tap`, `enrich`, and `poll_enrich`
  step URIs each carry `${header.id}` in the URI location
- **WHEN** each document loads
- **THEN** each load fails with the same token-class message naming the
  alternatives, with the per-step qualifier for its step

#### Scenario: nested destination steps are rejected

- **GIVEN** a route document whose `cache` step's `on_miss` sub-pipeline
  contains `- to: "seda:x/${header.id}"`, and a second document whose
  `circuit_breaker.fallback` contains the same step
- **WHEN** each document loads
- **THEN** each load fails with the token-class message naming the
  alternatives

#### Scenario: canonical destination steps are rejected

- **GIVEN** two canonical JSON documents whose `to` and `wire_tap` step config
  URIs each carry a runtime token in the URI location
- **WHEN** each canonical document parses
- **THEN** each parse fails with the token-class message naming the
  alternatives

#### Scenario: materialized template parameters stay legal

- **GIVEN** a route template whose `to` URI contains `{{topic}}` and a declared
  parameter `topic`
- **WHEN** the template materializes with `topic` resolved and the resulting
  route loads
- **THEN** the route loads with the substituted URI

#### Scenario: a namespace token clipped at the query renders redacted

- **GIVEN** three route documents: one with
  `- to: "https://user:${header.secret-sentinel?x}@host/x"` — the `?` clips the
  namespace token at `${header.secret-sentinel` and closes the authority window
  before the `@`, so the clipped token survives the canonical redaction
  byte-for-byte; one with
  `- to: "https://name@outer/a//user:${header.secret-sentinel?x}@host/x"` — a
  benign first authority window precedes the token, and the token's own window
  closes at the `?` before its `@`; and one with
  `- to: "https://user:secret{{a/b}}@host/x"` — the `/` inside the mustache
  token closes the window before an `@` that no window ever covers
- **WHEN** each document loads
- **THEN** each load fails naming the token class (`header` namespace for the
  first two, `mustache placeholder` for the third) and the alternatives, and
  each message contains neither `secret-sentinel` nor the substring `URI '`,
  with the token field rendered `[redacted]`

#### Scenario: credential-bearing templated URI omits the URI field

- **GIVEN** a route document with
  `- to: "https://user:secret-sentinel{{tenant?x}}@host/x"` (the `?` inside the
  mustache token closes the authority window before the `@`) and a second
  document with
  `- to: "kafka:orders?brokers=127.0.0.1:9092&password=hunter2&topic={{topic}}"`
- **WHEN** each document loads
- **THEN** each load fails with the token-class message naming the
  alternatives, and neither message contains `secret-sentinel`, `hunter2`, or
  the substring `URI '`

### Requirement: convert_body_to empty-body totality

The body converter `camel_api::body_converter::convert` SHALL convert an
empty body (`Body::Empty`) to `Text` yielding an empty string and to `Bytes`
yielding empty bytes (total conversions: an empty payload is a value), and
SHALL keep the conversion of an empty body to `Json` or `Xml` strict (a
`TypeConversionFailed` error: an empty JSON/XML document is not a valid
document). The rule applies uniformly across every path that reaches the
converter: the DSL `convert_body_to` step and the `RouteBuilder`
`convert_body_to` method (both via `ConvertBodyTo`), `Body::try_into_text` /
`Body::try_into_bytes_body`, and pipeline body coercion
(`BodyCoercingProcessor` / `BodyCoercingSegment` under a `Text`/`Bytes`
body contract). All other source/target pairs in the converter SHALL keep
their existing behaviour.

#### Scenario: empty body converts to empty text

- **GIVEN** an exchange whose input body is `Body::Empty`
- **WHEN** a route executes `- convert_body_to: text`
- **THEN** the step completes successfully and the next step observes the
  input body as `Body::Text("")`

#### Scenario: empty body converts to empty bytes

- **GIVEN** an exchange whose input body is `Body::Empty`
- **WHEN** a route executes `- convert_body_to: bytes`
- **THEN** the step completes successfully and the next step observes the
  input body as empty `Body::Bytes`

#### Scenario: empty body to JSON stays strict

- **GIVEN** an exchange whose input body is `Body::Empty`
- **WHEN** a route executes `- convert_body_to: json`
- **THEN** the step fails with a `TypeConversionFailed` error mentioning the
  empty-to-Json conversion

#### Scenario: empty body to XML stays strict

- **GIVEN** an exchange whose input body is `Body::Empty`
- **WHEN** a route executes `- convert_body_to: xml`
- **THEN** the step fails with a `TypeConversionFailed` error mentioning the
  empty-to-Xml conversion

#### Scenario: empty payload over convert_body_to text completes end to end

- **GIVEN** a compiled YAML route containing `- convert_body_to: text`
  executed on an exchange whose input body is `Body::Empty` (as produced by
  an HTTP producer receiving a 204 response with no body, or by a filtered
  flow that leaves no body)
- **WHEN** the route runs
- **THEN** the route completes without a `TypeConversionFailed` error and
  the downstream step receives `Body::Text("")`

### Requirement: Route-registration compile boundary rejects templated destination URIs from any authoring surface

The camel-core route compile boundary SHALL reject, at route compilation/registration
time and fail-closed, a static destination URI carrying a runtime template token, on
every authoring surface that compiles a `RouteDefinition` — the canonical
`RegisterRoute` lowering, the Rust builder surface (`to`, `to_layered`, `wire_tap`,
`enrich`, `poll_enrich`), and error-handler destination resolution — before the
endpoint is created. The guard applies to the **effective destination URI that reaches
endpoint creation**: an authored URI replaced by a `SkipTo` interception rule is never
resolved and is therefore judged at document load only, while the substituted target
URI, the real leg of a `DivertCopyTo` (reported as `to`), and its copy leg (reported as
`wire_tap`) are all guarded. Classification inherits the route-document guard's scope:
for `${…}` tokens the URI location — the text before the first `?` — is inspected;
`{{…}}` mustache placeholders are inspected in the whole URI.

The rejection SHALL reuse the same classifier and message shape as the route-document
guard: the offending token, its token class, and both alternatives
(`routing_slip` for a single computed destination, `recipient_list` for fan-out), with
the per-step qualifier for `wire_tap` (side send) and `enrich`/`poll_enrich`
(enrichment merges the reply). The check SHALL run once per route build, never per
exchange. Because the canonical registration failure text is persisted into the
`RouteFailed` journal event, the compile-boundary diagnostic SHALL redact credential
bytes at rendering time while classification still runs on the raw authored URI, and —
like the document guard — SHALL omit the URI field entirely (it SHALL NOT render the
URI; rc-gkuom; historical note: the earlier rendering through the canonical
URL-redaction helper `camel_api::redact::redact_url` leaked the authority credential
prefix when a `?` inside the token closed the authority window before the `@`, and
those bytes also survive the common prefix of that render with the raw URI, so no
prefix-based rendering is safe). The token field SHALL render the token text only when
BOTH gates pass: the canonical redaction of the URI still contains it byte-for-byte,
AND no `@` follows the token's first raw occurrence in the URI (a later `@` may sit
outside a masked authority window — a window closed early by a `/`, `?`, or `#` inside
or before the token leaves the apparent userinfo up to that `@` unmasked).
Otherwise (an unterminated token can swallow following query values, e.g. an
`authPassword`, or a token clipped at the introducer can carry userinfo bytes, e.g.
`${header.secret-sentinel`, or a token can sit in a later authority window behind a
benign first one) it SHALL render `[redacted]`. The
message keeps its shape, token class, qualifiers, and alternatives; synthetic
credential bytes in a rejected destination URI SHALL appear in neither the returned
error nor the persisted failure text.

Route-level error-handler destinations (`dead_letter_channel`, `handled_by`) are static
destination URIs with the same hazard: the route-document loader SHALL reject a
templated `dead_letter_channel` URI or `on_exception` `handled_by` URI where the
existing error-handler load validations run, and the compile boundary SHALL reject the
same URIs arriving through a programmatically built `ErrorHandlerConfig`. When a
canonical `RegisterRoute` command fails on this guard, both the error returned to the
caller and the failure text persisted on the route aggregate SHALL carry the
token-class message.

A templated `from:` URI SHALL NOT be rejected by this guard: a source URI is resolved
once at startup to create a consumer, has no per-exchange semantics, and the
alternatives are send-side patterns; a dynamic source is a different question outside
this guard. Language delegates (`${jsonpath:…}` and other non-runtime namespaces) SHALL
NOT be rejected by this guard either: the classifier's token-class list is
authoritative and unchanged.

#### Scenario: canonical RegisterRoute lowering rejects a templated to URI

- **GIVEN** a running runtime whose `mock` component is registered and a
  `CanonicalRouteSpec` whose `to` step URI carries `mock:x/${header.id}` in the URI
  location
- **WHEN** the route registers through the camel-core `RegisterRoute` command
- **THEN** registration fails naming the token, the `header` namespace class,
  and the alternatives `routing_slip` and `recipient_list`

#### Scenario: canonical registration failure text is persisted on the aggregate

- **GIVEN** the rejected registration from the previous scenario
- **WHEN** the route aggregate is loaded from the repository
- **THEN** the aggregate is in the Failed state and its failure text names the token,
  its class, and both alternatives — the same text the caller received

#### Scenario: credential bytes in a rejected destination URI are redacted

- **GIVEN** a running runtime whose `http`-shaped destination is
  `http://user:s3cret-sentinel@host/path/${header.id}?authPassword=top-secret-sentinel`
  with the templated URI submitted through a canonical `RegisterRoute` command
- **WHEN** registration fails on the guard and the failure text is read back from the
  persisted aggregate
- **THEN** neither the returned error nor the persisted failure text contains
  `s3cret-sentinel` or `top-secret-sentinel`, while the message still names the token,
  its class, and both alternatives

#### Scenario: an authority window closed by a token omits the URI field

- **GIVEN** a running runtime whose `mock` component is registered and a
  `CanonicalRouteSpec` whose `to` step URI is
  `https://user:secret-sentinel{{tenant?x}}@host/x` — the `?` inside the mustache
  token closes the authority window before the `@` (the guard fires before endpoint
  creation, so the scheme needs no registered component)
- **WHEN** registration fails on the guard and the failure text is read back from the
  persisted aggregate
- **THEN** neither the returned error nor the persisted failure text contains
  `secret-sentinel` or the substring `URI '`, the message names the `mustache
  placeholder` class and both alternatives, and the token field renders `[redacted]`
  because the canonical redaction of the URI no longer contains the token text

#### Scenario: a token that captured credential bytes renders redacted

- **GIVEN** a running runtime whose `mock` component is registered and a
  `CanonicalRouteSpec` whose `to` step URI is
  `mock:x/{{id?authPassword=leaked-sentinel` — the unterminated mustache starts before
  the `?`, so its token runs to the end of the URI and swallows the query credential
  bytes into the token field
- **WHEN** registration fails on the guard and the failure text is read back from the
  persisted aggregate
- **THEN** neither the returned error nor the persisted failure text contains
  `leaked-sentinel`, the message still names the `mustache placeholder` class and both
  alternatives, and the token field renders `[redacted]` because the canonical
  redaction of the URI no longer contains the token text

#### Scenario: canonical RegisterRoute lowering rejects a templated wire_tap URI

- **GIVEN** a running runtime whose `mock` component is registered and a
  `CanonicalRouteSpec` whose `wire_tap` step URI carries `mock:x/${body}`
- **WHEN** the route registers through the camel-core `RegisterRoute` command
- **THEN** registration fails naming the `body` class, the side-send qualifier, and the
  alternatives

#### Scenario: canonical RegisterRoute lowering accepts a clean to URI

- **GIVEN** a running runtime whose `mock` component is registered and a
  `CanonicalRouteSpec` whose `to` step URI is the static `mock:clean-canonical`
- **WHEN** the route registers through the camel-core `RegisterRoute` command
- **THEN** registration succeeds

#### Scenario: builder to rejects a templated URI at registration

- **GIVEN** a `RouteBuilder` route with `.to("mock:x/${header.id}")` and a running
  `CamelContext` with the `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration fails with the token-class message naming the alternatives

#### Scenario: builder to accepts a clean URI at registration

- **GIVEN** a `RouteBuilder` route with `.to("mock:clean-builder")` and a running
  `CamelContext` with the `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration succeeds

#### Scenario: builder to_layered rejects a templated URI at registration

- **GIVEN** a `RouteBuilder` route with `.to_layered("mock:x/${header.id}", layer)` and
  a running `CamelContext` with the `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration fails naming the token, its class, and the alternatives

#### Scenario: builder to_layered accepts a clean URI at registration

- **GIVEN** a `RouteBuilder` route with `.to_layered("mock:clean-layered", layer)` and
  a running `CamelContext` with the `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration succeeds

#### Scenario: builder wire_tap rejects a templated URI at registration

- **GIVEN** a `RouteBuilder` route with `.wire_tap("mock:x/${body}")` and a running
  `CamelContext` with the `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration fails naming the `body` class, the side-send qualifier, and the
  alternatives

#### Scenario: builder wire_tap accepts a clean URI at registration

- **GIVEN** a `RouteBuilder` route with `.wire_tap("mock:clean-tap")` and a running
  `CamelContext` with the `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration succeeds

#### Scenario: builder enrich rejects a templated URI at registration

- **GIVEN** a `RouteBuilder` route with `.enrich("mock:x/${header.id}")` and a running
  `CamelContext` with the `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration fails naming the token, the enrichment qualifier, and the
  alternatives

#### Scenario: builder enrich accepts a clean URI at registration

- **GIVEN** a `RouteBuilder` route with `.enrich("mock:clean-enrich")` and a running
  `CamelContext` with the `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration succeeds

#### Scenario: builder poll_enrich rejects a templated URI at registration

- **GIVEN** a `RouteBuilder` route with
  `.poll_enrich("file:<temp-dir>/p-${header.id}", 100)` and a running `CamelContext`
  with the polling-capable `file` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration fails naming the token, the enrichment qualifier, and the
  alternatives — on the `main` baseline this URI registers silently, so the red run
  records the acceptance

#### Scenario: builder poll_enrich accepts a clean URI at registration

- **GIVEN** a `RouteBuilder` route with `.poll_enrich("file:<temp-dir>", 100)` and a
  running `CamelContext` with the polling-capable `file` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration succeeds

#### Scenario: builder dead_letter_channel rejects a templated URI

- **GIVEN** a `RouteBuilder` route whose error handler is
  `.dead_letter_channel("mock:dlq/${header.id}")` and a running `CamelContext` with the
  `mock` component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration fails naming the token, its class, and the alternatives

#### Scenario: builder dead_letter_channel with a clean URI registers

- **GIVEN** a `RouteBuilder` route whose error handler is
  `.dead_letter_channel("mock:clean-dlc")` and a running `CamelContext` with the `mock`
  component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration succeeds

#### Scenario: builder on_exception handled_by rejects a templated URI

- **GIVEN** a `RouteBuilder` route with an `on_exception` clause whose `handled_by` URI
  carries `mock:x/${exception.message}` and a running `CamelContext` with the `mock`
  component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration fails naming the token, the `exception` class, and the
  alternatives

#### Scenario: builder on_exception handled_by with a clean URI registers

- **GIVEN** a `RouteBuilder` route with an `on_exception` clause whose `handled_by` URI
  is `mock:clean-handled` and a running `CamelContext` with the `mock`
  component registered
- **WHEN** the built `RouteDefinition` is added to the context
- **THEN** registration succeeds

#### Scenario: compile boundary rejects a templated SkipTo interception target

- **GIVEN** a route compilation whose `to` step carries a clean URI covered by a
  `SkipTo` interception rule whose target URI carries `mock:x/${header.id}`
- **WHEN** the route compiles
- **THEN** compilation fails naming the token, its class, and the
  alternatives

#### Scenario: compile boundary rejects a templated DivertCopyTo copy leg

- **GIVEN** a route compilation whose `to` step carries a clean URI covered by a
  `DivertCopyTo` interception rule whose copy URI carries `mock:tap/${body}`
- **WHEN** the route compiles
- **THEN** compilation fails naming the `body` class, the side-send
  qualifier, and the alternatives

#### Scenario: compile boundary rejects a templated DivertCopyTo real leg

- **GIVEN** a route compilation whose `to` step URI carries `mock:x/${header.id}` and
  is covered by a `DivertCopyTo` interception rule whose copy URI is clean
- **WHEN** the route compiles
- **THEN** compilation fails naming the token, the `header` class,
  and the alternatives, reported as `to`

#### Scenario: document dead_letter_channel is rejected at load

- **GIVEN** a route document whose route-level `error_handler.dead_letter_channel` URI
  carries `kafka:dlq/${header.id}`
- **WHEN** the document loads
- **THEN** loading fails naming the token, the `header` class, and the
  alternatives

#### Scenario: document dead_letter_channel with a clean URI loads

- **GIVEN** a route document whose route-level `error_handler.dead_letter_channel` URI
  is `log:clean-dlc`
- **WHEN** the document loads
- **THEN** the route loads

#### Scenario: document on_exception handled_by is rejected at load

- **GIVEN** a route document with an `on_exceptions` clause whose `handled_by` URI
  carries `seda:x/${exception.message}`
- **WHEN** the document loads
- **THEN** loading fails naming the token, the `exception` class, and the
  alternatives

#### Scenario: document on_exception handled_by with a clean URI loads

- **GIVEN** a route document with an `on_exceptions` clause whose `handled_by` URI is
  `mock:clean-handled`
- **WHEN** the document loads
- **THEN** the route loads

#### Scenario: templated from URI is not rejected by this guard

- **GIVEN** a route document whose `from:` URI carries `${header.id}`
- **WHEN** the document loads
- **THEN** the route loads — a source URI is outside the destination guard

#### Scenario: language delegate tokens are not rejected in destination URIs

- **GIVEN** a route document with `- to: "seda:x/${jsonpath:$.a}"`
- **WHEN** the document loads
- **THEN** the route loads — the token-class list is authoritative for delegates

### Requirement: log.message wrapped explicit null is rejected at load

In a declarative route, a `log: { message: { ... } }` config whose wrapped
expression object sets `value` to an explicit JSON or YAML `null` SHALL be
rejected at load with a specific `CamelError::RouteError` naming `log.message`
and stating that `value: null` is not a valid log message value. For the
explicit-null case this null check SHALL run BEFORE the exactly-one source
count ("Script file source on expression objects") and BEFORE `source_file`
resolution ("Script file resolution and loading"), so a null plus any
selector form — or none — produces the null error, not the alternatives
error or a file diagnostic. Valid non-null and omitted-value log message
configurations keep every existing behavior: bare strings stay Simple
expressions, wrapped plain strings stay literals, and each selector form
resolves exactly as before.

#### Scenario: null with no selector is rejected with the null error

- **GIVEN** a route file containing `log: {message: {value: null}}`
- **WHEN** the route file is loaded (both the YAML and JSON entry points)
- **THEN** load fails with `log.message: \`value: null\` is not a valid log
  message value; set \`value\` to a string or remove it`
- **AND** the error does not contain the exactly-one alternatives text

#### Scenario: null with a selector is rejected with the null error

- **GIVEN** `log: {message: {value: null, simple: "Got ${body}"}}` and the
  same config with `value: null` combined with each other selector form
  (`language`+`source`, `source_file`, `rhai`, `jsonpath`, `xpath`, `js`,
  `minijinja`)
- **WHEN** the route file is loaded
- **THEN** load fails with the same null error in every combination
- **AND** for the `source_file` combinations the failure happens before any
  file IO, even when the referenced file is missing

#### Scenario: valid non-null forms are unchanged

- **GIVEN** `log: "Got ${header.h}"`, `log: {message: "plain"}`,
  `log: {message: {value: "plain"}}`, `log: {message: {value: "null"}}`,
  `log: {message: {simple: "Got ${body}"}}`,
  `log: {message: {language: "simple", source: "Got ${body}"}}`,
  `log: {message: {rhai: "1 + 1"}}`, `log: {message: {jsonpath: "$.a"}}`,
  `log: {message: {xpath: "/a/b"}}`, and
  `log: {message: {source_file: "hello.rhai"}}` next to a non-empty
  `hello.rhai`
- **WHEN** the route file is loaded (both entry points)
- **THEN** each config lowers exactly as before this requirement was added:
  `log: "Got ${header.h}"` and `log: {message: "plain"}` lower to Simple
  expressions (the message field always uses Simple for bare and plain
  wrapped strings), `log: {message: {value: "plain"}}` and
  `log: {message: {value: "null"}}` lower to literals, a `value` string
  containing `${` (e.g. `{value: "Got ${header.h}"}`) lowers to a Simple
  expression, and each selector form lowers to its per-form expression

#### Scenario: js and minijinja log message selectors lower to their languages

- **GIVEN** `log: {message: {js: "exchange.id"}}` and
  `log: {message: {minijinja: "{{ body }}"}}`
- **WHEN** the route file is loaded (both entry points)
- **THEN** each config lowers to the per-form expression with language `js`
  (respectively `minijinja`) — the new keys are accepted at the
  `log.message` position alongside its existing selector forms

### Requirement: canonical log.message language boundary

The canonical v2 route conversion (`compile_declarative_route_to_canonical`) SHALL accept a `log.message` expression only in the `simple` language — the accepted language set is exactly `{simple}`. A bare-string log message and a wrapped `simple` expression SHALL convert unchanged (the canonical `Log` step spec carries the message source as a plain string). A `log.message` expression in any other language — `rhai`, `jsonpath`, `xpath`, `js`, `minijinja`, or a name not registered in the language registry — SHALL fail the canonical conversion with a typed error that names `log.message`, the offending language, and the allowed set (`simple`). The full-DSL (v1) path is NOT restricted by this boundary: a `log.message` expression in any registered language SHALL keep lowering to the evaluating declarative-log step. The canonical boundary SHALL NOT change the parse vocabulary: `log.message` parses exactly the selector forms it accepted before — now including `js` and `minijinja`, which join the inline shorthand vocabulary at all 13 resolver call sites without changing any position's existing per-position form set — and the language check runs only at canonical conversion. A bare string (`log: "x"`) and a plain wrapped string (`log: {message: "x"}`) lower to Simple expressions; an explicit `value` string (`log: {message: {value: "x"}}`) lowers to a literal value source unless it contains `${`, in which case it lowers to a Simple expression.

#### Scenario: simple-language log message converts to canonical

- **GIVEN** a route with `log: "Got ${header.h}"` and a route with
  `log: {message: {simple: "Got ${header.h}"}}`
- **WHEN** `compile_declarative_route_to_canonical` runs on each route
- **THEN** each conversion succeeds and the canonical `Log` step carries the
  message source `Got ${header.h}`

#### Scenario: non-simple log message language is rejected naming the allowed set

- **GIVEN** a route with `log: {message: {rhai: "1 + 1"}}`
- **WHEN** `compile_declarative_route_to_canonical` runs on the route
- **THEN** the conversion fails with a typed error naming `log.message`, the
  language `rhai`, and the allowed set — the error contains `simple` as the
  allowed language and does not succeed silently

#### Scenario: unregistered log message language is rejected naming the allowed set

- **GIVEN** a route with
  `log: {message: {language: "no-such-language", source: "x"}}`
- **WHEN** `compile_declarative_route_to_canonical` runs on the route
- **THEN** the conversion fails with the same typed error naming
  `log.message`, the language `no-such-language`, and the allowed set
  (`simple`)

#### Scenario: js and minijinja log message shorthands parse but fail the canonical conversion

- **GIVEN** routes with `log: {message: {js: "exchange.id"}}` and
  `log: {message: {minijinja: "{{ body }}"}}`
- **WHEN** each route is parsed with the DSL entry points
- **THEN** parsing succeeds and the message lowers to an expression with
  language `js` (respectively `minijinja`)
- **WHEN** `compile_declarative_route_to_canonical` runs on each route
- **THEN** each conversion fails with the same allowed-set error naming
  `simple`

### Requirement: Permission value sources enforce exactly-one at parse time

Once a route document deserializes into the authoring AST and permission
lowering reaches a `security_policy.permission` value-source mapping
(`yaml_source_to_value_source` in `crates/camel-dsl/src/yaml.rs`, rc-gddb2
REJECT-ON-AMBIGUITY), the DSL SHALL reject it at parse time unless it
specifies exactly one non-null source among `literal`, `header`, and
`property`. Malformed value-source mappings (deserialization type errors)
and earlier permission-form checks MAY fail first with their own errors;
this requirement governs the lowering-stage exactly-one rejection. The
rejection SHALL be a route error whose message names the field
(`resource` or `action`), contains `must specify exactly one of: literal,
header, or property`, and reports the set of non-null sources found —
`none set` when no source is non-null, otherwise the sources in the
canonical order `literal, header, property` (e.g. `(set: literal, header)`).
An explicit `null` sibling SHALL count as absent (serde `Option`
deserialization), so a mapping with one non-null source and one or more
explicit `null` siblings is accepted, while a mapping whose sources are
all `null` or absent fails with `(set: none set)`. A `resource` or
`action` field with no mapping authored at all — or explicitly `null` —
SHALL NOT trip this rejection: each field independently falls back to its
documented default header source (`x-resource` for `resource`, `x-action`
for `action`). A mapping that sets exactly one source SHALL resolve to the
corresponding `PermissionValueSource` variant (`Literal`, `Header`, or
`Property`). The parse-time behavior is owned by this DSL requirement; the
route-lint requirement "R-SCHEMA mirrors runtime exactly-one permission
value sources" cites the parser anchor and mirrors this message wording in
schema diagnostics, owning lint severity, count, and anchoring.

#### Scenario: single literal source resolves

- **GIVEN** a route whose `security_policy.permission.action` sets only
  `action: { literal: "read" }`
- **WHEN** the route document is parsed
- **THEN** parsing succeeds and the action resolves to the `Literal`
  value source carrying `"read"`

#### Scenario: single header source resolves

- **GIVEN** a route whose `security_policy.permission.resource` sets only
  `resource: { header: "CamelResourceId" }`
- **WHEN** the route document is parsed
- **THEN** parsing succeeds and the resource resolves to the `Header`
  value source carrying `"CamelResourceId"`

#### Scenario: single property source resolves

- **GIVEN** a route whose `security_policy.permission.resource` sets only
  `resource: { property: "route.resource" }`
- **WHEN** the route document is parsed
- **THEN** parsing succeeds and the resource resolves to the `Property`
  value source carrying `"route.resource"`

#### Scenario: no source key is rejected

- **GIVEN** a route whose `security_policy.permission.resource` is an
  empty mapping (`resource: {}`)
- **WHEN** the route document is parsed
- **THEN** parsing fails with a message containing `security_policy
  permission resource`, `exactly one`, and `(set: none set)`

#### Scenario: two sources are rejected

- **GIVEN** a route whose `security_policy.permission.resource` sets two
  sources (e.g. `literal` and `header`), or whose `action` sets two
  sources (e.g. `header` and `property`)
- **WHEN** the route document is parsed
- **THEN** parsing fails with a message naming the offending field
  (`resource` or `action`), containing `exactly one`, and listing the
  found sources in canonical order (e.g. `(set: literal, header)`)

#### Scenario: three sources are rejected

- **GIVEN** a route whose `security_policy.permission.resource` sets all
  three sources (`literal`, `header`, and `property`)
- **WHEN** the route document is parsed
- **THEN** parsing fails with a message containing `security_policy
  permission resource` and the full canonical set `(set: literal, header,
  property)`

#### Scenario: absent field keeps the default header source

- **GIVEN** a route whose `security_policy.permission` declares a `policy`
  but no `resource` or `action` mapping at all
- **WHEN** the route document is parsed
- **THEN** parsing succeeds and the resource/action resolve to the
  documented defaults (the `x-resource` / `x-action` header sources) —
  no exactly-one rejection is raised for the absent keys

### Requirement: Repeatable route pattern override for camel run

`camel run --routes` SHALL accept the flag more than once, with exactly one
value per occurrence (the value is never split on delimiters; a `,` inside a
value stays literal). Every occurrence SHALL append one glob pattern to the
override list, preserving argument order. The override list SHALL replace the
`Camel.toml` `routes` list and the default glob — resolution precedence stays:
override list, else non-empty config list (verbatim, in declared order), else
the default glob `routes/*.yaml`; an absent flag with a present-but-empty
config list falls back to the default glob. Patterns SHALL reach discovery
verbatim and unexpanded, in argument order. Discovery SHALL evaluate each
pattern's JSON authorization independently: a pattern whose file target names
`.json` authorizes JSON for its own matches only, and a broad pattern — any
pattern whose file target does not name `.json` — SHALL still refuse a
`.json` file matched by that pattern with the `json_requires_explicit_pattern`
failure class, even beside a `.json`-targeting occurrence in the same
invocation. Discovery output order SHALL be deterministic: within one
pattern, matches in ascending file-name order per directory (pinned `glob`
0.3.4 order); patterns in list order (argument order for the override, or
declared order for `Camel.toml`). A single occurrence resolves to a
one-pattern override list; resolution and discovery behave as the
single-value flag did.

#### Scenario: Command line with two occurrences reaches run as an ordered list

- **GIVEN** the argument vector `camel run --routes routes/a.yaml --routes
  routes/b.json`
- **WHEN** the CLI arguments are parsed
- **THEN** the run command carries the override list
  `["routes/a.yaml", "routes/b.json"]` in that exact order

#### Scenario: Two occurrences override the config list and load both families

- **GIVEN** a tempdir with `routes/a.json` (route id `from-json`) and
  `routes/b.yaml` (route id `from-yaml`), and a `Camel.toml` with
  `routes = ["other/*.yaml"]`
- **WHEN** route patterns resolve with the override list
  `["<dir>/routes/*.yaml", "<dir>/routes/*.json"]`
- **THEN** the resolution is exactly that override list — the config list is
  not used — and discovery over it returns exactly the route ids
  `[from-yaml, from-json]` in that order (argument order, not file-name
  order)

#### Scenario: Broad occurrence still refuses JSON beside a JSON-targeting occurrence

- **GIVEN** a tempdir with `routes/a.json` and `routes/b.yaml`
- **WHEN** discovery runs with the override list
  `["<dir>/routes/*", "<dir>/routes/*.json"]`
- **THEN** discovery fails with the `json_requires_explicit_pattern` failure
  class naming `a.json` and the pattern `<dir>/routes/*` — the
  `.json`-targeting second occurrence does not authorize the broad first
  occurrence's matches

#### Scenario: Single occurrence is a one-pattern override

- **GIVEN** a `Camel.toml` with `routes = ["other/*.yaml"]` and the override
  list `["routes/*.yaml"]`
- **WHEN** route patterns resolve
- **THEN** the resolution is exactly `["routes/*.yaml"]`, and the config list
  `["other/*.yaml"]` is not used

#### Scenario: Absent flag uses the config list verbatim

- **GIVEN** no `--routes` occurrence and a `Camel.toml` with
  `routes = ["r1/*.yaml", "r2/*.json"]`
- **WHEN** route patterns resolve
- **THEN** the resolution is exactly `["r1/*.yaml", "r2/*.json"]`

#### Scenario: Empty config list falls back to the default glob

- **GIVEN** no `--routes` occurrence and a `Camel.toml` with an empty
  `routes` list
- **WHEN** route patterns resolve
- **THEN** the resolution is exactly the default glob `routes/*.yaml`

