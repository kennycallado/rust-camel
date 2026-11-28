# Proposal: route-stop-through-carry

## Why

A dispatch-cancelled route invocation must stop without retry and without
reaching the error handler. On the post-invoke path in `run_steps`
(`crates/camel-core/src/lifecycle/adapters/route_compiler.rs`) the check used to
match a **bare** `CamelError::ConsumerStopping` and rebuild it. Since
`CamelError::WithCleanup` exists, a transacted segment reports a stop as a carry
whose primary is `ConsumerStopping`; that shape missed the bare match and fell
into retry/error-handler handling — a graceful stop turning into a retry storm,
with the carry's cleanup context dropped.

**Mission finding (states the record): the production fix is already on `main`.**
`rc-bwvyt` was closed by mission 641 commit `7c311433b`, squash-merged as
`8641df9d8` ("feat(api): carry cleanup context in CamelError", bd `rc-n4y8j`) —
the same change that made the carry reachable. `run_steps` now calls
`is_cancelled_failure(&outcome)` (which reads `CamelError::primary()`) and
returns the **original** outcome; the exhaustion branch uses
`is_graceful_stop(&error)` likewise. Verified on `main` at `3483ab817`.

What is missing is the **contract lock**: the only coverage is a helper unit test
(`post_invoke_cancel_sees_the_primary_of_a_carry`) that calls
`is_cancelled_failure` directly. It cannot catch a regression in the branch
ordering (short-circuit moved after the metrics/handler call), nor a revert of
the branch to the bare match, nor the "a carry that is not a stop still retries"
direction at pipeline level. Mission 646 delivers that lock plus the required
matching-site audit.

## What Changes

- `openspec/specs/async-lifecycle-correctness/spec.md`: MODIFIED
  "Per-dispatch cancellation stops an enqueued exchange between steps" — the
  short-circuit is stated for the carried form and preserves the original error;
  two scenarios added (carried stop short-circuits; a carry whose primary is not
  a stop is not short-circuited).
- `crates/camel-core/src/lifecycle/adapters/route_compiler_tests.rs`: four
  behavioural tests driving `run_steps` with the dispatch token cancelled
  mid-step, the prescribed names:
  `post_invoke_carry_of_consumer_stopping_short_circuits`,
  `post_invoke_bare_consumer_stopping_is_unchanged`,
  `post_invoke_carry_of_a_business_error_still_retries`,
  `carried_stop_does_not_emit_retry_attempts`.
- `design.md`: the matching-site audit table (every bare-variant match on an
  error in `route_compiler.rs` and its tests, fixed or justified).

**Excluded:** no production-code change (already landed at `8641df9d8`); no
`camel-processor` change; no `transacted_segment.rs` change; nothing in
`join_scope_baked.rs`, `camel-sql` producer comments, `camel-test/tests/dev_watch*`
or `scripts/xtask/**` (mission 645's surface); no new dependency; no archive.

## Acceptance criteria

- The four prescribed tests exist with those exact names, drive `run_steps`, and
  pass.
- Mutation evidence (uncommitted, then restored), recorded in the park:
  reverting the post-invoke branch to the bare `ConsumerStopping` match fails
  tests 1 and 4 while 2 and 3 pass; widening the predicate to any `WithCleanup`
  fails test 3; returning a freshly constructed `ConsumerStopping` fails test 1
  on carry identity.
- Every bare-variant match on an error in `route_compiler.rs` and
  `route_compiler_tests.rs` is listed in the audit table with fixed/justified.
- `openspec validate route-stop-through-carry --type change --json` passes.
- Existing camel-core suites stay green (lib + boundary suite).

## Risk budget

- Diff is test-only plus spec prose. No public API, no runtime path, no schema,
  no new dependency; the only build risk is test code.
- Over-broad short-circuit (swallowing a non-stop carry) is the failure mode this
  change guards against; test 3 fails if it appears.
- Out of bounds: touching mission 645's files, changing `run_steps` behaviour,
  or weakening the existing helper test.
