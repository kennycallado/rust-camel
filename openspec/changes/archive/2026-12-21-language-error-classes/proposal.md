# Proposal: language-error-classes

## Why

bd rc-fukc6 (e_opus-verified): language error classes are inconsistent across
the language crates. `camel-language-xpath` already maps every evaluate-path
failure to structured `LanguageError::EvalFailure { class, position, detail }`
with payload-free static details (canon:
`openspec/specs/language-value-boundary/spec.md`, "Evaluation errors carry
typed diagnostics"), but `camel-language-jsonpath` and
`camel-language-minijinja` still return legacy free-form
`LanguageError::EvalError(String)` on several evaluate paths:

- jsonpath body coercion, oversized-input refusal, and query-engine failures
  embed engine/error text (`format!("...: {e}")`, the query string) into the
  legacy string. `LanguageError::class()` already reports the generic
  `Runtime` class for any `EvalError` (`camel-language-api/src/error.rs:99-
  105`), so callers CAN match the variant — but they cannot discriminate
  limit vs conversion vs runtime failures, and the mapped
  `ExpressionFailed` keeps `cause: None` (free-form payloads carry no fixed
  redacted cause per the canon), so routes lose the
  `Processor error: <fixed detail>` cause that structured payloads provide.
- minijinja's two wall-clock timeout arms return legacy `EvalError` although
  `ExpressionErrorClass::Timeout` exists exactly for this failure
  (`camel-api/src/error.rs:100-101`).

Structured classes make failures programmatically matchable
(`LanguageError::class()`), give routes a fixed redacted cause through
`to_expression_failed` (renders as `Processor error: <detail>`), and align the
two crates with xpath.

## What Changes

- `camel-language-jsonpath` (`src/lib.rs` only): oversized input →
  `EvalFailure { class: Limit, detail: Some("input exceeds maximum allowed
  size") }` (xpath's exact text); body coercion failure → `Conversion` +
  static `body is not JSON and cannot be coerced`; coercion-did-not-produce-JSON
  → `Conversion` + static `body coercion did not produce JSON`; query engine
  failure → `Runtime` + static payload-free detail (no query text, no engine
  Display). Invalid-JSON-text stays `Conversion` (already structured).
- `camel-language-minijinja` (`src/engine.rs` only): both timeout arms
  (inline `evaluate` + standalone `render`) → `EvalFailure { class: Timeout,
  position: None, detail: Some("minijinja execution timeout") }`; template
  lookup in `evaluate` routes through the existing `map_render_error`;
  `spawn_blocking` join failures → `Runtime` with static detail; non-UTF-8
  output (both paths) → `Conversion` with static detail. All details static —
  no error Display embeds.
- Tests pin class + exact static detail for every changed arm; no payload text
  leaks (exact-string assertions).
- Minimal delta to `language-value-boundary` extending the typed-diagnostics
  requirement with jsonpath/minijinja classification sentences.

Excluded (follow-up bd, split by master): Camel.toml limits sections for
jsonpath/xpath (`language_limits.rs`, `camel-config`); `docs/**`; all other
crates; no public API changes beyond error variant shape; behavior otherwise
identical.

## Acceptance criteria

- Every changed evaluate-path arm returns structured `EvalFailure` with the
  exact class/detail pinned by a named unit test (design.md test matrix:
  5 jsonpath + 5 minijinja pins; no format! embeds of query text, body text,
  or engine Display in any changed arm's detail).
- `cargo test -p camel-language-jsonpath -p camel-language-minijinja` green;
  gates per mission order green; `openspec validate` clean.

## Risk budget

Low: single-file changes in two leaf language crates, no new crate, no
cross-crate surface change. Legacy→structured variant swap is observable to
callers matching on `LanguageError` variants — accepted (that is the point:
classes become matchable). Defensive invariant arms (coercion-did-not-produce-
JSON) keep behavior; only the error shape changes.
