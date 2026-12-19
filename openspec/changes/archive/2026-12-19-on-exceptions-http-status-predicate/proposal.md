# Proposal: on-exceptions-http-status-predicate

## Why

HTTP failures are typed: `camel-http` raises `CamelError::HttpOperationFailed { status_code, .. }` when the upstream status falls outside `okStatusCodeRange`. The `error_handler.on_exceptions` clause can select that variant by `kind`, but it cannot discriminate by status: routing 4xx differently from 5xx today requires a `handled_by` delegate route whose `steps` run a `choice` over the `CamelHttpResponseCode` header (see `docs/src/concepts/error-handling.md` "classify" example). The docs deliberately do not promise a matcher (rc-6et85 pass). A first-class clause predicate on the status range removes the delegate boilerplate for the most common HTTP triage (client fault vs server fault) and keeps matching on the typed field, not on parsing the rendered message.

## What Changes

- Add an optional clause-level field `status_range: Option<String>` to `error_handler.on_exceptions` clauses (`RouteDslOnException`, `DeclarativeOnException`).
- Syntax: `"LO-HI"` inclusive bounds (`"400-499"`, `"500-599"`) or a single status (`"503"`). Status values must be valid HTTP codes (100-599).
- Load-time rejection of invalid ranges (empty, non-numeric, wrong arity, reversed, out-of-bounds) with an error naming the field.
- Semantics: matches ONLY `CamelError::HttpOperationFailed` whose `status_code` is inside the inclusive range; other error kinds never satisfy the conjunct; combines with `code`/`kind`/`message_contains` as an AND, like the existing fields; declaration order/precedence unchanged.
- Regenerate checked-in schema/TS artifacts (`schemas/dsl/route-schema.json`, `crates/camel-lint/schema/route-schema.json`, `schemas/ts/RouteDslOnException.ts`).
- Update `docs/src/concepts/error-handling.md` (predicate-first HTTP triage, classifier route demoted to legacy alternative) and `docs/src/yaml-dsl/route-level-config.md` (clause field table).
- Delta spec: ADD-only requirement under the `error-handler` capability.

Excluded: no new runtime predicate abstraction, no camel-api/camel-processor/camel-http changes (the compiled matcher closure already covers it), no classifier machinery, no new lint rule.

## Acceptance criteria

- A clause `status_range: "400-499"` catches a thrown 404 `HttpOperationFailed`; a 503 does not match it but matches `"500-599"`.
- Non-HTTP errors (`Business`, `ProcessorError`, `Io`) never satisfy a `status_range` clause.
- `status_range` ANDs with `kind`/`message_contains`; the `kind: "*"` catch-all still works.
- Invalid range syntax fails at load with a clear error naming `status_range`.
- `cargo xtask schema --check` passes with regenerated artifacts committed.
- Engine-level route test proves 4xx lands in the 4xx clause and 5xx in the 5xx clause.

## Risk budget

Load-time parse errors must not break existing routes (field is optional, serde default `None`; `deny_unknown_fields` only affects new keys). Schema regeneration is mechanical (`cargo xtask schema`). Backward compatible: no existing scenario changes.

Affected crates: camel-dsl. Bd: rc-snxso.
