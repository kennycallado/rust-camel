# Proposal: empty-body-text-conversion

## Why

`convert_body_to: text` fails with `cannot convert Empty body to Text` on a
legitimate empty payload — an HTTP 204 response or a filtered flow that produces
no body. `crates/camel-api/src/body_converter.rs` maps `Body::Empty` to `Err`
for `Text`, `Json`, `Bytes` and `Xml`. An empty payload is a value, not a
malformed document: Apache Camel returns null/empty rather than throwing, and
every other mainstream ecosystem treats empty→text/bytes as total. The
telephony integration hit this in production (bd rc-uqw72, p3).

## What Changes

- `Body::Empty -> BodyType::Text` yields `Body::Text("")` (was an error).
- `Body::Empty -> BodyType::Bytes` yields empty `Body::Bytes` (was an error).
- `Body::Empty -> BodyType::Json` and `-> Xml` stay **strict** (still errors):
  a JSON/XML document cannot be empty; leniency there would manufacture
  invalid documents.
- Every other pair in `convert` keeps its current behaviour byte for byte.
- No change to `Body` itself, any component's body handling, or the `Stream`
  arm. Data formats own their own Empty policies and do not call
  `body_converter::convert`.
- A new `dsl` capability requirement ADDs the totality rule (no existing
  requirement owns body-conversion semantics; verified `data-formats` and
  `dsl` specs).

### Affected callers (recon at main 4d729c8be)

All callers go through `camel_api::body_converter::convert` (directly or via
`try_into_*` / `body_contract` coercion):

1. `camel-processor/src/convert_body.rs` — `ConvertBodyTo` processor, the DSL
   `convert_body_to` step (and the bare `StepAccumulator::convert_body_to`
   builder path in `camel-builder/src/lib.rs`; the DSL compile path wraps it
   in `StreamCacheService`). Empty→Text/Bytes now succeed where they failed.
2. `camel-core/src/lifecycle/adapters/body_coercing.rs` —
   `BodyCoercingProcessor` (`wrap_if_needed`, used by `route_compiler.rs`
   per-step body contracts). Same relaxation. Reachable in production from
   `SqlEndpoint::body_contract()` (`camel-sql`, `use_message_body_for_sql`
   non-batch returns `Some(BodyType::Text)`): the SQL producer already
   accepts `Body::Text("")` and ignores the body unless
   `allow_dynamic_query=true`, so this is not a guard.
3. `camel-core/src/lifecycle/adapters/outcome_composition.rs` —
   `BodyCoercingSegment` (outcome pipeline). Same relaxation.
4. `camel-api/src/body.rs` — `try_into_text/json/bytes_body/xml` wrappers.
   Same relaxation for the Text/Bytes pair. `camel-redis`
   (`extract_echo_message`) calls `try_into_text` but already maps errors to
   `""` via `unwrap_or_default` — behaviour-preserving. Language
   `try_into_xml`/`try_into_json` callers (xpath/jsonpath) are unaffected —
   those pairs stay strict.
5. HTTP paths: the HTTP **consumer** delivers `Body::Stream`, which the DSL
   `StreamCacheService` already materializes to `Body::Bytes(empty)` — no
   change there. The reported failure is the HTTP **producer** path: a 204
   response leaves the exchange body as `Body::Empty`
   (`camel-http/src/lib.rs` skips assignment when `response_body.is_empty()`),
   and a subsequent `convert_body_to: text` step failed. That step now
   completes.
6. `ContentNegotiation` (`camel-processor/src/content_negotiation.rs`) is a
   header-only gate and never touches the body — verified; no behaviour
   change possible there.

### Tests asserting the old error (test-only, not guards)

`grep "cannot convert Empty"` hits only the converter's own arms, but two
unit tests assert the old Text behaviour by matching
`CamelError::TypeConversionFailed` without that substring, and break with
the fix. They are assertions of the old behaviour, not production guards;
both are updated (strict-pair error coverage moves to `Empty -> Json`):

- `camel-core/src/lifecycle/adapters/body_coercing.rs:127`
  (`empty_to_text_fails_with_coercion_error`)
- `camel-processor/src/convert_body.rs:89` (`invalid_conversion_returns_err`)

## Acceptance criteria

- `Empty -> Text == ""`, `Empty -> Bytes == empty`, `Empty -> Json` errors,
  `Empty -> Xml` errors (converter unit tests).
- End-to-end: a route with `convert_body_to: text` over an empty body
  completes and the next step sees `""`; red on main `4d729c8be`.
- No caller depended on the error as a guard (verified: the two tests that
  assert the old error are test-only assertions of old behaviour, updated
  to the new contract with strict-pair coverage preserved).
- Spec delta ADDs the totality rule to `dsl`.

## Risk budget

Low: two match arms in one pure function, all other pairs byte-identical.
Risk of hidden reliance on the old error is covered by the caller audit
above. Out of bounds: lenient Json/Xml, `Stream` arm, `Body` shape changes,
component body handling.

Bd: rc-uqw72
