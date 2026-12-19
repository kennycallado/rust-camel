# Proposal: on-exceptions-uri-vocabulary

## Why

The `error_handler.on_exceptions` kind vocabulary classifies `CamelError`
variants into matchable kinds, intentionally-unmatchable startup fail-fast
kinds, and deferred kinds. The audit for bd rc-j73x9 (follow-up to rc-5u8co)
found `InvalidUri` in the matchable vocabulary while `EndpointUri` — the
same endpoint-URI family — is intentionally unmatchable, with no recorded
reason for the asymmetry.

The audit (design.md), corrected after an expert-review finding and a
design-time runtime probe, establishes:

- `EndpointUri` is raised only by endpoint-URI construction/merge at YAML
  parse and route assembly — startup fail-fast only → unmatchable, as
  canon already records.
- `InvalidUri` is raised by URI/parameter parsing at endpoint build and
  consumer creation (startup windows), **and** at runtime by
  producer-side rejections — the audited built-in example being the
  Redis component, which rejects a producer-side `command=XREADGROUP`
  endpoint with `CamelError::InvalidUri` on the first exchange
  (`camel-component-redis/src/executor.rs:362`, propagated unchanged
  through the retry loop and producer). The public `Processor` contract
  (`camel-api/src/processor.rs:11-22`) permits any producer to surface
  `CamelError` variants at exchange time, so runtime sources are not
  limited to this example. A design-time probe (scripted RESP server
  driving the real executor) confirms the Redis raise happens at
  exchange-processing time, so `on_exceptions kind: InvalidUri` clauses
  are live and can fire today.

## What Changes

- Keep `InvalidUri` in the vocabulary and record WHY it is matchable while
  `EndpointUri` is not: the vocabulary doc comment and the classification
  guard test's startup-unmatchable comment gain the runtime raise path and
  its citations.
- Add a permanent test in `camel-component-redis` proving the runtime
  raise path (producer-side XREADGROUP dispatch returns
  `CamelError::InvalidUri`).
- Canon: MODIFIED `dsl/spec.md` requirement
  `on_exceptions exception-kind vocabulary coverage` — document the
  `InvalidUri` runtime raise path and the deliberate asymmetry with
  `EndpointUri`; all 8 existing scenario headers preserved, one scenario
  added.
- Docs: `docs/src/concepts/error-handling.md` gains a short note on
  unmatchable startup kinds and the `InvalidUri` exception.

Excluded: no vocabulary or matcher changes, no behaviour change, no new
lint rule, no classifier machinery, no ADR edits.

## Acceptance criteria

- The asymmetry is documented in code (both doc comments), canon (delta),
  and docs; the guard test classification is unchanged and green.
- `camel-component-redis` test proves the runtime `InvalidUri` raise.
- `cargo test -p camel-dsl` and `cargo test -p camel-component-redis`
  green; gates green; `openspec validate` clean.

## Risk budget

Minimal: comments, one additive component test, docs, canon prose. No
runtime behaviour change anywhere.

Affected crates: `camel-dsl` (doc comments), `camel-component-redis`
(additive test).
bd: rc-j73x9.
