# Design: route-stop-through-carry

## Approach

**No production-code change.** The contract is already implemented on `main` at
`3483ab817`: `run_steps` short-circuits a dispatch-cancelled failure through
`is_cancelled_failure(&outcome)`, which resolves `CamelError::primary()` before
deciding, and returns the **original** outcome; the exhaustion branch uses
`is_graceful_stop(&error)` and returns the original error. Both landed in
`8641df9d8` (bd `rc-n4y8j`), the same change that made the carry reachable.
This change locks the behaviour and records the audited surface.

The lock is four behavioural tests in the existing `#[path]` test module
`crates/camel-core/src/lifecycle/adapters/route_compiler_tests.rs`. They drive
the **real** `run_steps` with a `DISPATCH_CANCEL` scope and a segment double
that mirrors the transacted segment's reporting shape: it cancels the dispatch
token **while in flight**, then returns `PipelineOutcome::Failed(carry)`. The
token must be cancelled mid-flight — a token cancelled before entry makes the
pre-step check fire first and the post-invoke branch is never reached. A
recording `RouteErrorHandler` double counts `match_policy`, `retry_step` and
`handle_step` entries, so the assertions distinguish "short-circuited before
the handler" from "handler ran and produced the same visible error".

Why not extend the existing helper test
(`post_invoke_cancel_sees_the_primary_of_a_carry`)? It calls
`is_cancelled_failure` directly. It cannot catch: the short-circuit being moved
after `match_policy`; a revert to the bare
`matches!(err, CamelError::ConsumerStopping)`; or an over-broad match that also
swallows a non-stop carry. Those are branch-level properties. The helper test
stays as-is (it pins the predicate), the new tests pin the branch.

### Test shapes

| Test | Segment returns | `trace` | Handler | Assertions |
|---|---|---|---|---|
| `post_invoke_carry_of_consumer_stopping_short_circuits` | `WithCleanup { primary: ConsumerStopping, cleanup: RollbackUncertain, outcome: Detached }` | false | recording, would retry any match | outcome is that same carry with all three fields intact; `match_policy`/`retry_step`/`handle_step` calls 0; entries 1 |
| `post_invoke_bare_consumer_stopping_is_unchanged` | bare `ConsumerStopping` | false | recording | outcome is `Failed(ConsumerStopping)`; handler calls 0; entries 1 |
| `post_invoke_carry_of_a_business_error_still_retries` | `WithCleanup { primary: ProcessorError, … }` on entry 1; `Completed` after | false | retrying double (re-invokes once) | `match_policy` 1, `retry_step` 1, entries 2, outcome `Completed` |
| `carried_stop_does_not_emit_retry_attempts` | carried stop | **true** (`TracedSegmentStep` branch) | recording, plus a `MetricsCollector` double | handler calls 0; entries 1; **no** `pipeline_disposition` counter |

Test 3's `Completed` is a `run_steps` contract under the double: the real
`DefaultRouteErrorHandler` stops redelivery at its own dispatch hook, which is a
different layer (see audit row 13). The test proves the post-invoke branch did
not swallow the carry — not that the production handler redelivers.

Mutation evidence (run in STAGE 3, uncommitted, then restored):

- revert the post-invoke branch to the bare `ConsumerStopping` match → tests 1
  and 4 fail, 2 and 3 pass (the tests discriminate exactly the fixed property);
- widen the predicate to any `WithCleanup` → test 3 fails (over-broad match);
- return a freshly constructed `ConsumerStopping` instead of the original
  outcome → test 1 fails on the carry-identity assertions.

### Matching-site audit

`route_compiler.rs`, its helpers called from the pipeline, and its tests —
every place that matches an error value, with a carry now reachable:

| # | Site | Shape | Ruling |
|---|---|---|---|
| 1 | `run_steps` pre-step cancel check (`:611`–`:612`) | constructs `Failed(ConsumerStopping)` | N/A — pre-step, no incoming error to unwrap |
| 2 | `run_steps` post-invoke check (`:648`) | `is_cancelled_failure(&outcome)` → `is_graceful_stop` → `primary()`; returns the original outcome | fixed at `8641df9d8`; locked by this change |
| 3 | `run_steps` exhaustion branch (`:704`) | `is_graceful_stop(&error)`, returns the original error | already carry-aware |
| 4 | `run_steps` `_ =>` fallbacks (`:757`, `:765`) | construct `ProcessorError` for future-variant arms | N/A — no incoming error is read |
| 5 | `is_cancelled_failure` (`:555`) | delegates to `is_graceful_stop` → `primary()` | carry-aware |
| 6 | `record_language_eval_failure` (called at `:665`; `shared/observability/adapters/tracer.rs:243`) | destructures `error.primary()` | carry-aware (classifies by primary) |
| 7 | `finish_span_outcome` (`:864`) | passes `Failed(e)` through; its `record_exception` reads `e.classify()` and `e.primary()` | carry-aware |
| 8 | `RouteChannelService::call` CircuitBreaker gate (`:~1051`) | `cb.after_result(&result)`; `circuit_breaker.rs:549` matches `e.primary()` | carry-aware |
| 9 | `RouteChannelService::call` `handle_boundary` sites (`:1014`, `:1032`, `:1040`) | security/breaker gate errors, not pipeline outcomes | N/A — `run_steps` output never reaches them |
| 10 | `route_helpers::deliver_result` (`route_helpers.rs:381`) | `is_graceful_stop` for b′ suppression | carry-aware; own carry test at `route_helpers.rs:578` |
| 11 | tests `route_compiler_tests.rs:1578,1613` | bare `matches!(e, CamelError::ConsumerStopping)` | justified — pre-step cancel tests; the error is constructed by the check, never a carry |
| 12 | tests `route_compiler_tests.rs:2150–2183` | helper unit test | carry-aware |
| 13 | adjacent, out of file: `camel-processor/src/error_handler.rs` `retry_step` (`:386`, `:399`, `:460`) | synthesises a bare `ConsumerStopping` at all three dispatch hooks (before the loop, between attempts, and after a failed attempt) | **reachable by a carry over a non-stop error under a cancelled dispatch**, and it drops the business primary and the cleanup context. Pre-existing Task 4 behaviour, not introduced here; requirement 3 forbids short-circuiting that carry, so fixing it is a separate `camel-processor` change. bd follow-up `rc-ddw4c` (discovered-from `rc-bwvyt`). |

No other match on a carry-capable error exists in the file. Sites 1, 4, 9 are
not matches on an incoming pipeline error; 2, 3, 5, 6, 7, 8, 10 are carry-aware;
11 is a constructed error; 13 is reachable and deferred with a ticket.

Uses ADR-0024 (`PipelineOutcome` above Tower; `Completed`/`Stopped` → `Ok` at
the reply-channel adapter) and ADR-0043 (between-step cancellation returning
`Failed(ConsumerStopping)`). The canonical statement of the short-circuit is in
`openspec/specs/async-lifecycle-correctness/spec.md`; this change adds the
carried form there (see `specs/`). `direct-dispatch` states the surrender
semantics but not the short-circuit contract; `sql-transactions` already states
the carry's shape.

Artifact hash: produced by `scripts/bless-hash.sh <change-dir>` (the prebuilt
`xtask hash-artifacts` walk over the change directory), not by concatenating
the three files.

## Affected crates

- `camel-core`: test module `lifecycle/adapters/route_compiler_tests.rs` only
  (four tests + three test doubles). No `src` behaviour change.
- `openspec`: delta spec for `async-lifecycle-correctness`.

No new dependency, no public API, no schema, no metrics/label change.

## Architecture boundaries

Runtime layer only, and only its test surface: `run_steps` is the pipeline
executor one layer above Tower (ADR-0024) and stays untouched. No DSL,
component, service, language or function boundary is crossed. The change does
not alter the data/control plane split — no runtime command, no journal entry.

## Alternatives considered

- **Test the helper only** — rejected: cannot detect branch-order or
  over-broad-match regressions (see above).
- **Integration test under `crates/camel-core/tests/`** — rejected:
  `run_steps`, `SharedSnapshot`, `CompiledStep` and `DISPATCH_CANCEL` are
  `pub(crate)`; the `#[path]` sibling module is the established seam for this
  suite (same shape as the dispatch-cancel suite).
- **Close the ticket with no diff** — rejected: the pipeline-level contract has
  no test, and the required matching-site audit is not recorded anywhere.
- **Widen the short-circuit to any `WithCleanup`** — rejected: requirement 3;
  a carry over a business error must still reach retry/handler (test 3).
- **Fix `camel-processor`'s retry hook here** — rejected: out of this mission's
  surface and a behaviour change that needs its own spec; deferred to bd.
