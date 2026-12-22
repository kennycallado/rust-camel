# Design: simple-body-size-functions

## Approach

Keep the current behavior — `${body.size()}`, `${body.isEmpty()}`, bare
`size()`, and bare `isEmpty()` fail at parse time with the `unknown function`
error — and make that contract explicit instead of adding language surface.
Three deliverables: a canon delta (new `simple-language` capability), crate
`CONTEXT.md` / `README.md` wording, and parse-error tests.

### Probe evidence

- `parse_atom` (parser.rs ~1118): `Token::Word(word)` followed by `(` calls
  `parse_call(word, ...)`. `parse_call` (~1170) maps a fixed name set — `int`,
  `string`, `default`, `min`, `max`, `has_header`, `has_property` — to
  `CallKind`, and returns `unknown function` for everything else. Dotted words
  tokenize as one `Token::Word`, so `body.size()` reaches `parse_call` as
  `"body.size"` and is rejected; `body.size` without `(` stays a field lookup
  (`Value::Null` on non-JSON bodies). Bare `size()` / `isEmpty()` are rejected
  the same way.
- `body_field_value` (evaluator.rs ~252): `Body::Stream` already errors on
  field paths; non-JSON bodies yield `Value::Null`; a JSON body with key
  `size` yields its native value. The evaluator works in
  `serde_json::Value` space; raw `Body` variants are visible but no size or
  emptiness operation exists.
- Commit `fd0439ef0` shows whole-body semantics are serialization-dependent
  (a bare `${body}` keeps the native byte-sequence array for `Bytes`).
- Commit `7fb8759f1` (rc-asbry, closed) rewrote the CXF override test to a
  valid Simple predicate; grep finds no `${body.size()}` usage left in
  `crates/**` or `docs/**`.
- Doc drift, corrected here: crate `CONTEXT.md` still says atoms include
  "exactly five calls" (`int`, `string`, `default`, `min`, `max`) and never
  names `has_header` / `has_property`; those two are canon in
  `openspec/specs/language-value-boundary/spec.md` (commit `2f5a82fca`), and
  the crate README lists no calls. This change supersedes the "five calls"
  wording with the full seven-name closed set in crate docs and canon. The
  parser itself (parser.rs `parse_call` ~1170) has accepted the seven names
  since `2f5a82fca` for the two presence calls. Canon line
  `language-value-boundary/spec.md` (~2514) still carries the five-name
  clause; a MODIFIED delta in this change aligns it. Residual drift outside
  this change's bounds, recorded for the master's park report:
  `docs/adr/0092-simple-scalar-expressions.md` §"The five calls"
  (lines ~66, ~76) and `docs/src/languages/simple.md` (seven-call table, no
  method-call rejection note). The crate README also advertises
  `${body} != null && ${body} != ''` as a body-emptiness test, which is wrong
  for an empty `Bytes` body; that row is corrected in scope. The Apache Camel
  Java `body.size()` form is OGNL method invocation through reflection, which
  this crate deliberately does not implement.

### Decision

Keep rejecting. Rationale against implementing:

1. **No consumer.** The only usage was removed by rc-asbry; builder docs and
   crate docs no longer reference `${body.size()}`.
2. **Ambiguous semantics.** `size()` per body variant has no obvious single
   meaning: `Text` (chars vs bytes), `Json` scalar (undefined), `Xml` (bytes?),
   `Stream` (unknown length without draining). Whatever is chosen becomes
   canon; nothing forces the choice now.
3. **New grammar surface.** A receiver method-call form (`lookup.method(...)`)
   is a different grammar concept than the flat function-call form. Adding it
   for two functions contradicts the closed-set design recorded in
   `CONTEXT.md` and ADR-0092's bounded-scalar philosophy.
4. **Camel parity is weaker than it looks.** In Apache Camel, `body.size()` is
   OGNL reflection over the runtime body object, not a Simple built-in. A
   narrow `size()`/`isEmpty()` pair would diverge from Camel as much as it
   aligns.

`isEmpty()` alone is coercion-free and defensible, but it ships no consumer
either; it is recorded as a possible future slice if a consumer appears, not
part of this change.

## Affected crates

- `camel-language-simple`: `CONTEXT.md` + `README.md` wording; parse-error
  tests in `tests/scalar_expressions.rs` (predicate mode) and
  `tests/template_mode.rs` (template slots). No `src/` change.
- openspec change dir only otherwise.

## Architecture boundaries

Entirely inside the Languages bounded context (`camel-language-simple`). No
Runtime, DSL, Components, Services, or Functions boundary is crossed; no
`camel-language-api` contract changes. The canon delta creates the
`simple-language` capability so future Simple grammar work has a home.

## Alternatives considered

- **Implement `body.size()` + `body.isEmpty()`** — rejected: no consumer,
  ambiguous per-variant semantics, new method-call grammar surface
  (see Decision).
- **Implement bare `size()` / `isEmpty()` only** — rejected: same ambiguity,
  and the bare forms read as global functions over an implicit receiver,
  which is implicit coercion by another name.
- **Defer the decision** — rejected: rc-d8gje asks for a decision; the
  unknown-function error is already shipped behavior, so documenting it is
  the minimal closure.

## Phases

Omitted — single-phase change (documentation + tests, one slice).

Bd: rc-d8gje
