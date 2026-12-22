# Proposal: simple-body-size-functions

## Why

Builder docs and a CXF override test once used `${body.size()} > ...`. Before the
parser tightening this parsed as a body-field path and silently resolved to
`Value::Null`; today `body.size` followed by `(` reaches `parse_call`, which
rejects it with a clear `unknown function` parse error. bd **rc-d8gje** asks for
a decision: implement Camel-style `body.size()` / `isEmpty()` / `size()`
functions, or keep rejecting them and document the supported predicate forms.
The only consumer was removed by `7fb8759f1` (rc-asbry, closed); no
`${body.size()}` usage remains in crates or docs.

## Decision (carried forward)

**Keep rejecting.** The unknown-function parse error is the contract. This
change documents that contract instead of adding language surface:

- Canon delta: new `simple-language` capability describing the closed
  function-call surface and the absence of a method-call surface.
- Crate `CONTEXT.md` / `README.md`: state the closed function set, the
  supported predicate forms, and that receiver method calls
  (`${body.size()}`, `${body.isEmpty()}`) fail at parse time.
- Tests: pin the `unknown function` parse error for `body.size()`,
  `body.isEmpty()`, bare `size()`, and bare `isEmpty()`, in predicate mode and
  in template slots; pin that known calls keep parsing.

Full evidence and the rejected implement-alternative live in `design.md`.

## What Changes

- Included:
  `openspec/changes/simple-body-size-functions/specs/simple-language/spec.md`
  (new `simple-language` capability) and
  `openspec/changes/simple-body-size-functions/specs/language-value-boundary/spec.md`
  (MODIFIED `Simple bounded scalar expression grammar`: the five-name call
  clause becomes the seven-name closed set); crate `CONTEXT.md` and
  `README.md` wording; parse-error tests in
  `crates/languages/camel-language-simple`.
- Excluded: parser and evaluator behavior changes; public API churn; any
  change outside `camel-language-simple` and the openspec change dir;
  `docs/**` (master items recorded in the park report instead).

## Acceptance criteria

- `openspec validate simple-body-size-functions --type change --json` passes.
- New tests pin the `unknown function` parse error for the four call forms
  (`body.size()`, `body.isEmpty()`, bare `size()`, bare `isEmpty()`) in both
  predicate mode and template slots; existing crate tests stay green (counts
  recorded before/after).
- Crate `CONTEXT.md` replaces the "exactly five calls" wording with the
  seven-name closed set (`int`, `string`, `default`, `min`, `max`,
  `has_header`, `has_property`, with arities 1/1/2/2/2/1/1).
- Crate `README.md` gains the closed-set call list, states that receiver
  method calls fail with the `unknown function` parse error, and corrects the
  body-emptiness predicate row (`${body} != null && ${body} != ''` is not a
  general emptiness test).
- No file under `crates/languages/camel-language-simple/src/` changes.
- The `language-value-boundary` delta lands with the seven-name call set, so
  canon carries no contradicting five-name clause after archive.

## Risk budget

Documentation-only change to one language crate plus its tests; behavior is
unchanged, so regression risk is minimal. Out of bounds: `docs/**`, other
crates, ADRs, grammar changes.

Bd: rc-d8gje
