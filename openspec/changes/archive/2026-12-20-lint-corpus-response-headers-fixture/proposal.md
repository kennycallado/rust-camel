# Proposal: lint-corpus-response-headers-fixture

## Why

Two deferred findings from the rc-ni8qu review (bd rc-sy2zg, on landed 2f5addfd):

1. **Corpus fixture gap.** The zero-false-positives corpus gate
   (`crates/camel-cli/tests/lint_corpus.rs`) has NO fixture exercising REST
   `response.headers`. The opacity class rc-ni8qu fixed — free-form header
   maps must never be walked as route fields (header names like `uri`/`to`/
   `endpoints` are user data, not DSL keys) — is pinned only by focused unit
   tests in `camel-lint`. A walk rewrite could regress without tripping the
   corpus gate, the very gate that asserts zero false positives over every
   in-tree route file.
2. **Unreachable typed-AP branch.** The container dispatch in
   `typed_ap_schemas` consumers (`camel-lint/src/document.rs:398`, policy in
   `camel-lint/src/schema_context.rs:330-338`) is dead with the current
   schema: the first-container-wins policy exists only in a comment.

## What Changes

- Add `crates/camel-cli/tests/fixtures/lint-corpus/rest-response-headers.yaml`:
  a valid REST route whose `response.headers` map carries header names that
  collide with route-field vocabulary (`uri`, `to`, `endpoints`), lints CLEAN
  through the production catalog (zero diagnostics, no baseline entry).
- Add two explicit tests in `crates/camel-cli/tests/lint_corpus.rs` mirroring
  the ws-plain-uri precedent (rc-32bti): a zero-diagnostic lock whose
  non-vacuity Act B places the SAME header URI (`timer:foo?frequency=1s`) at
  the operation-level `to:` and asserts `R-URI-known:unknown-option` on
  `frequency` (proving the walk validates real endpoints), plus a
  discovery-membership proof. Coverage is the class "leaked header endpoint
  that produces a diagnostic" — endpoint leakage alone is already caught by
  the camel-lint unit pins; silent re-entry (no emission) is unwitnessed and
  accepted (see design).
- Resolve finding 2 as note + test (the branch is dead by free-form
  shadowing — see design): strengthen the branch comment in
  `camel-lint/src/document.rs` with the shadowing evidence, pin
  first-container-wins THROUGH the actual walker with a direct `walk` call
  and two distinguishable synthetic container-AP candidates
  (`typed_ap_dispatch_first_container_wins`), and pin the walk-reachability
  invariant (every container-typed AP owner is free-form) in
  `camel-lint/src/schema_context.rs` (`container_typed_ap_owners_are_free_form`).
- One-sentence `camel-lint/CONTEXT.md` update naming the typed-AP dispatch
  policy (it now names the schema-context walk policy but not this arm).

Excluded: any change to lint behaviour, `ROUTE_SCHEMA`, the corpus baseline
(expected empty delta), or files outside `camel-cli` (tests/fixtures + tests)
and `camel-lint` (schema_context/document + CONTEXT.md).

## Acceptance criteria

- `cargo test -p camel-cli --test lint_corpus` passes; the new fixture is in
  the discovered set; a `response.headers` walk regression that leaks a
  diagnostic-producing header endpoint (e.g. the timer URI with its unknown
  `frequency` option) trips the gate (lock test + set-equality evidence); a
  clean-only leak is caught by the camel-lint endpoint-list pins instead.
- The first-container-wins policy is pinned through the actual walker
  (`typed_ap_dispatch_first_container_wins`), and the walk-reachability
  invariant — every container-typed AP owner is free-form — is pinned by
  `container_typed_ap_owners_are_free_form`; both in `camel-lint`.
- No lint behaviour change: baseline RON untouched; all corpus diagnostics
  identical to pre-change.
- `openspec validate lint-corpus-response-headers-fixture --type change`
  passes (`skip_specs: true` — test/fixture-only).

## Risk budget

Low: additive test/fixture/comment surface only. Risk of a fixture emitting
unexpected diagnostics is retired by the design-time probe (passed). Out of
bounds: schema edits to make the dispatch arm reachable, baseline edits,
behavioural lint changes.

Bd: rc-sy2zg
