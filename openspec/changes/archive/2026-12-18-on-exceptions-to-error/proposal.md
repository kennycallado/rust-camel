# Proposal: on-exceptions-to-error

## Why

An `error_handler.on_exceptions` clause that authors a `to:` step loses it at
load. The clause lowering (`camel-dsl/src/compile.rs`, `compile_declarative_steps`
+ the inline filter) keeps only `Processor`/`Classified` steps; every other
lowered variant is dropped and reported only through a warn that claims the
steps "require registry resolution" — false for `to:`, which is an
endpoint-URI routing step, not a registry-resolution step. The author's
cleanup hop silently vanishes; when the clause also sets `handled: true`, load
fails with the generic "no executable steps remain" error that never names the
dropped `to:`. Either way the route misbehaves without a truthful signal.
(bd: rc-bh0ct, user feedback item 6.)

## What Changes

- **Included:** a load-time rejection for a `to:` step anywhere inside an
  `on_exceptions` clause's inline `steps` (any depth), firing before the
  generic filtered-steps warn and before the `handled=true` "no executable
  steps remain" error. The `CamelError::RouteError` names
  `error_handler.on_exceptions`, the offending `` `to:` `` step, and the
  `handled_by` remedy. Executable tests (YAML + JSON) in camel-dsl. An ADD-only
  delta requirement in the error-handler canon. A minimal note in
  `docs/src/concepts/error-handling.md`.
- **Excluded:** supporting `to:` inline (audited against canon and rejected —
  see design.md); changing `wire_tap` or any other dropped step family (a bd
  follow-up records the extension candidate); new lint rules; classifier
  machinery; changes to the transacted-block rejection, `handled_by`, inline
  `Processor`/`Classified` steps, the filtered warn, or the generic
  `handled=true` error.

## Acceptance criteria

- A YAML and a JSON route whose clause carries a `to:` step fail load with the
  specific error naming `on_exceptions` and `to`, with and without
  `handled: true`.
- A clause whose inline steps are only unsupported inline (non-executable)
  keeps the existing behaviour: with at least one executable step remaining,
  the filtered warn fires and the route loads; with `handled: true` and no
  executable steps remaining, the existing generic error fires.
- All existing on_exceptions/transacted tests stay green.

## Risk budget

- **Acceptable:** previously-loading routes that placed `to:` in a clause now
  fail load — that silent misbehaviour is the bug; rejection is the fix.
- **Out of bounds:** new runtime capability in the error-handler builder
  (inline endpoint dispatch); widening the rejection beyond `to:` in this
  change.

Affected crates: `camel-dsl`. Reference: CONTEXT-MAP.md — DSL lowering rules
("error-handler policy binds at load"), bd rc-bh0ct.
