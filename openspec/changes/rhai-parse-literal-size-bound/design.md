# Design: rhai-parse-literal-size-bound

## Approach

Extend `compile_error_to_parse_error` (`crates/languages/camel-language-rhai/src/lib.rs:280`),
the single choke point all four compile call sites already flow through
(three production call sites serving the four `create_*` entry points, plus
the test-gate twin), adding a
`LiteralTooLarge` match arm beside the existing `ExprTooDeep` special case
in the full `match e.err_type()`:

```rust
let reason = match e.err_type() {
    rhai::ParseErrorType::ExprTooDeep => format!(
        "max-expression-depth {} or max-function-expression-depth {} exceeded",
        r.max_expression_depth, r.max_function_expression_depth
    ),
    rhai::ParseErrorType::LiteralTooLarge(label, _) => match label.as_str() {
        "Size of array literal" => format!("max-array-size {} exceeded", r.max_array_size),
        "Number of properties in object map literal" => format!("max-map-size {} exceeded", r.max_map_size),
        "Length of string" => format!("max-string-size {} exceeded", r.max_string_size),
        _ => e.to_string(),
    },
    _ => e.to_string(),
};
```

The bound comes from `resolve_rhai_limits` (`r.*`), mirroring the eval-time
`data_too_large_detail` canon shape `<limit-name> <bound> exceeded`; the
variant's own bound is NOT rendered (label used for classification only, same
rule as the eval-time `ErrorDataTooLarge` mapping). Unrecognized labels keep
rhai's own text verbatim — identical fallback to non-`ExprTooDeep` parse
errors today. The error stays `LanguageError::ParseError { expr, reason }`;
no class or enum changes (parse errors carry no `ExpressionErrorClass` —
class parity with the `ExprTooDeep` mapping is the unchanged variant shape).

## Probe log (pinned rhai 1.27.0, registry source, verified this mission)

- Variant: `ParseErrorType::LiteralTooLarge(String /*label*/, usize /*bound*/)`
  (`src/types/parse_error.rs:185`); Display `"{typ} exceeds the maximum
  limit ({max})"`. Raised only at parse time, so only create-time failures
  are affected.
- Raise sites (exhaustive): array literal guard
  `max_array_size() > 0 && array.len() >= max_array_size()` →
  label `"Size of array literal"` (parser.rs:926); object-map literal guard
  → `"Number of properties in object map literal"` (parser.rs:1056);
  tokenizer string-length guard → `LexError::StringTooLong(max)` →
  `"Length of string"` (tokenizer.rs:450/574/721 → parse_error.rs:278).
- Limit None behavior: `create_base_engine` (lib.rs:748) sets all engine
  limits unconditionally from `resolve_rhai_limits` — an unconfigured
  (`None`) size limit resolves to the rust-camel runtime default
  (10_000 array/map, 1_048_576 string) and the guard is active; the reason
  names that resolved default. Explicit `Some(0)` skips rhai's guard
  (`> 0` check) — rhai "0 = unlimited" semantics, contradicting
  ADR-0011's unconditional-sandbox posture; out of scope for this change,
  filed as bd rc-z8pix.
- Canon (quoted): `openspec/specs/language-value-boundary/spec.md`
  requirement "Rhai limit and timeout details name the tripped limit and
  its configured bound" — "…a stable, operand-free string of the form
  `<limit-name> <bound> exceeded`, where `<limit-name>` is lowercase-kebab
  and matches the `RhaiLimitsConfig` config key, and `<bound>` is the
  resolved configured value (rust-camel default when unconfigured)…",
  including the compile-time `ExprTooDeep` clause this change extends;
  "Free-form payloads (`EvalError`, `ParseError` reason) SHALL keep
  `cause: None`" (redaction: limit name + numeric bound are engine
  constants, no exchange data).
- Existing tests: parse-time `ExprTooDeep` exact-reason tests
  (lib.rs:~6555), eval-time limit-detail tests (lib.rs:6236+
  `limit_detail_names_*`), `test_rhai_oversize_array_trips_max_array_size`
  (lib.rs:2501, eval-time — unaffected). New tests go after the depth tests.
## Spec decision

Delta, not `skip_specs`: this is normative operator-facing error text that
extends an existing canon requirement; the delta modifies
`language-value-boundary` "Rhai limit and timeout details name the tripped
limit and its configured bound", reproducing the full requirement text plus
all eight existing scenarios and adding four parse-time scenarios.

## Affected crates

- `camel-language-rhai`: one match arm in `compile_error_to_parse_error`;
  new create-time tests. No public API change; eval-time mapping untouched.

## Architecture boundaries

Languages layer only. `RhaiLimitsConfig` (camel-language-api) is read-only
input; no api/model/component changes, no hexagonal boundary crossings.

## Risk budget

Acceptable: the default-bound test builds a 10 001-element literal script.
Out of bounds: eval-time details, redaction contract, public error enums.
