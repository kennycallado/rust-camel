# Design: empty-body-text-conversion

## Approach

One pure-function change plus contract documentation:

1. In `crates/camel-api/src/body_converter.rs`, replace the two error arms:

   - `(Body::Empty, BodyType::Text)` → `Ok(Body::Text(String::new()))`
   - `(Body::Empty, BodyType::Bytes)` → `Ok(Body::Bytes(Bytes::new()))`

   `(Body::Empty, BodyType::Json)` and `(Body::Empty, BodyType::Xml)` keep
   their `TypeConversionFailed` errors. Every other arm is untouched. The
   `Stream` arm is untouched. `(Body::Empty, BodyType::Empty)` already
   returns `Ok(Body::Empty)` and is untouched.

2. Update the unit tests that assert the old contract:
   - `camel-api/src/body_converter.rs` — its own Empty→Text/Bytes error tests.
   - `camel-core/src/lifecycle/adapters/body_coercing.rs:127`
     (`empty_to_text_fails_with_coercion_error`) — repoint strict-error
     coverage to `Empty -> Json`.
   - `camel-processor/src/convert_body.rs:89` (`invalid_conversion_returns_err`)
     — same: assert `Empty -> Json` still errors, and add `Empty -> Text`
     success coverage.

3. Add an end-to-end test proving the step path, not just the converter: a
   route with `convert_body_to: text` over an empty body completes and the
   next step observes `""`. This test must be shown red on main `4d729c8be`
   before the fix lands (recorded failure text kept in the mission park).

4. Spec: ADD a requirement to the `dsl` capability stating the totality rule
   (Empty→Text/Bytes total, Empty→Json/Xml strict). No MODIFY of existing
   requirements.

## Affected crates

- `camel-api`: the two match arms + unit-test updates.
- `camel-core`: test update only (`body_coercing.rs` unit test repointed to
  the strict pair); triggers the camel-core component lanes.
- `camel-processor`: test update (`convert_body.rs` unit test) + end-to-end/
  step-level test coverage (no source change — `ConvertBodyTo` delegates to
  `convert` and inherits the new behaviour).
- `camel-dsl`: end-to-end YAML route test (no source change).
- No component crate changes: `camel-http`, `camel-sql`, `camel-redis`
  inherit the relaxation through the pipeline/`try_into_text` (audit below).

## Caller audit (who can now proceed where they used to fail)

All callers funnel through `camel_api::body_converter::convert`, directly or
via `Body::try_into_*` wrappers and `body_contract()` coercion:

| # | Caller | Path | Effect of the change |
|---|--------|------|----------------------|
| 1 | `ConvertBodyTo<P>` service | `camel-processor/src/convert_body.rs` — the DSL `convert_body_to` step (compile.rs wraps it in `StreamCacheService`) and the bare `StepAccumulator::convert_body_to` builder path (`camel-builder/src/lib.rs`) | Empty→Text/Bytes steps now succeed; the failure the telephony report hit disappears |
| 2 | `BodyCoercingProcessor` (`wrap_if_needed`) | `camel-core/src/lifecycle/adapters/body_coercing.rs`, wired by `route_compiler.rs` per-step body contracts | A step contract of Text/Bytes over an empty inbound body now coerces to empty instead of failing. Production contract source: `SqlEndpoint::body_contract()` (`camel-sql`, non-batch + `use_message_body_for_sql` → `Some(Text)`); the SQL producer already accepts `Body::Text("")` and only reads the body when `allow_dynamic_query=true` — not a guard |
| 3 | `BodyCoercingSegment` | `camel-core/src/lifecycle/adapters/outcome_composition.rs` (outcome pipeline) | Same relaxation on the outcome path |
| 4 | `Body::try_into_text` / `try_into_bytes_body` | `camel-api/src/body.rs` | Convenience wrappers now return `Ok(empty)` for `Empty`. `camel-redis` `extract_echo_message` uses `try_into_text` but already maps errors to `""` (`unwrap_or_default`) — behaviour-preserving. Language `try_into_xml`/`try_into_json` (xpath/jsonpath) unaffected — those pairs stay strict |
| 5 | HTTP consumer | Delivers `Body::Stream`; the DSL `StreamCacheService` already materializes empty streams to `Body::Bytes(empty)` — already succeeded before this change | No behaviour change |
| 6 | HTTP producer | A 204/empty response leaves the exchange body as `Body::Empty` (`camel-http/src/lib.rs` skips assignment when `response_body.is_empty()`); a following `convert_body_to: text` step failed — the reported production failure | That step now completes; downstream sees `""` |
| 7 | `ContentNegotiation` | `camel-processor/src/content_negotiation.rs` | Verified header-only gate; never touches the body; cannot observe this change |

Guard audit: the old error text `cannot convert Empty` appears only in the
`body_converter.rs` match arms, but two unit tests assert the old Empty→Text
failure by matching `TypeConversionFailed` without that substring:
`camel-core/src/lifecycle/adapters/body_coercing.rs:127` and
`camel-processor/src/convert_body.rs:89`. Both are test-only assertions of
the old behaviour — not production guards — and are updated (strict-pair
error coverage moves to `Empty -> Json`). No production code branches on the
error.

## Architecture boundaries

- Runtime semantics of a pure converter function inside `camel-api`; no
  cross-crate API change, no new port/adapter, no config surface.
- DSL layer: only a test addition proving the YAML step end-to-end.
- Components: untouched; they inherit the relaxation through the pipeline.
- The strictness split is the blessed contract: emptiness is a valid
  *unstructured* payload (text/bytes) but an invalid *document* (json/xml).
  Users needing a JSON document from an empty payload must materialize one
  explicitly (e.g. `set_body`).

## Phases

Omitted — single-phase change: one source edit, test updates, one spec delta.
