# Proposal: rhai-parse-literal-size-bound

## Why

Rhai's parse-time data-size guard (`ParseErrorType::LiteralTooLarge`) trips at
`create_*` time for oversized array/map/string literals, but
`compile_error_to_parse_error` special-cases only `ExprTooDeep`; every
`LiteralTooLarge` keeps rhai's own Display text (`Size of array literal
exceeds the maximum limit (N) ...`) — no lowercase-kebab limit name, unlike
the eval-time mapper, which names `max-array-size {n} exceeded` per the canon
requirement "Rhai limit and timeout details name the tripped limit and its
configured bound". Operators see a raw engine label instead of the configured
`RhaiLimitsConfig` key. bd **rc-urfne** (p3, discovered-from rc-53uro).

## What Changes

- Extend `compile_error_to_parse_error` in
  `crates/languages/camel-language-rhai` to map the three parse-time
  `LiteralTooLarge` labels to `<limit-name> {resolved bound} exceeded`:
  `Size of array literal` → `max-array-size`, `Number of properties in
  object map literal` → `max-map-size`, `Length of string` →
  `max-string-size`. Unrecognized labels keep rhai's text verbatim.
- Delta spec: modify the language-value-boundary requirement (same canon
  home as the eval-time mapper).
- Tests: create-time parse errors for array/map/string literals carry the
  configured bound; unconfigured limits name the rust-camel default bound.

Excluded: eval-time mapping (untouched), public API changes, other crates,
`docs/**`.

## Acceptance criteria

- Oversized array/map/string literals fail at create time with a
  `LanguageError::ParseError` whose reason is exactly
  `max-array-size|max-map-size|max-string-size {resolved} exceeded`.
- Unconfigured size limits name the resolved default bound.
- Existing crate tests stay green (counts recorded before/after).

## Risk budget

Single-crate, single-function extension behind an existing choke point.
Acceptable: test runtime for the default-bound case (10 001-element literal).
Out of bounds: eval-time behavior, redaction contract, error enums.
