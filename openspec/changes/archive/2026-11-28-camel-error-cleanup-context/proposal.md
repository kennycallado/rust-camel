# Proposal: camel-error-cleanup-context

## Why

The sql-transactions block-timeout requirement says finalization uncertainty
"is carried in the outcome, not substituted for it". The segment's outcome is
`PipelineOutcome::Failed(CamelError)`, and today `CamelError` has no channel for
cleanup context: the `(Some(primary), Err(uncertainty))` cleanup row keeps only
the primary and emits the uncertainty as a `warn!` side channel. Programmatic
consumers — error handlers, the DLQ, redelivery, operators reading `Result` —
never see the uncertainty.

`@experts/e_opus` ruled on 2026-11-28 (session
`ses_dddbc5050ffegS0qDXsuWSgm8X`, ruling B) that finalization uncertainty must
travel in the outcome and that the typed channel it needs lives in `camel-api`;
this change is the ruled carry delta (slice 1). bd: `rc-n4y8j`.

## What Changes

- `CamelError` gains `WithCleanup { primary, cleanup, outcome }`: the primary
  failure boxed and kept as `#[source]`, the cleanup uncertainty
  (`TransactionError::RollbackUncertain`/`CommitUncertain`) and the
  `TransactionOutcome` as typed fields.
- `with_cleanup(self, cleanup, outcome)` builds the carry; `primary()` returns
  the innermost non-wrapper error and `cleanup()` exposes the carry's cleanup
  pair.
- `classify()` and `variant_name()` delegate to `primary()`. The structural
  error-handler and `on_exceptions` matching, HTTP/gRPC/WS status projections,
  and metric/trace labels also observe the primary — a wrapped `Timeout` is
  still a Timeout.
- `Clone` clones `WithCleanup` field by field; delegating would silently drop
  the cleanup context on redelivery/DLQ clone paths.
- `ALL_CAMEL_ERROR_VARIANTS` grows 29 → 30. `WithCleanup` is a transparent
  wrapper, not a matchable handler kind.
- No new `TransactionError` variant (604d). `PipelineOutcome` and the ADR-0024
  §3.5 reply-channel adapter are unchanged.

Explicitly excluded: the segment does not yet report the carry
(`crates/camel-core/src/transacted_segment.rs` is slice 2, `rc-ngk4e`), and
`crates/components/camel-sql/**` belongs to slice 2 as well. The MCP projection
is owned by mission 639 and is not touched.

## Acceptance criteria

- Every prescribed test exists and passes: classification/variant-name
  delegation, field-by-field clone, primary `source()`, variant-table inclusion,
  error-handler matching through the primary, HTTP projection through the
  primary.
- Per-crate lanes pass for every crate the consumer audit touches:
  `cargo test -p camel-api`, `-p camel-dsl`, `-p camel-processor`,
  `-p camel-component-http`, `-p camel-component-grpc`, `-p camel-component-ws`,
  `-p camel-component-direct`, `-p camel-component-jms`,
  `-p camel-component-rabbitmq` (local gate: `--lib`; the container suite is a
  declared `docker` lane), `-p camel-component-redis`,
  `-p camel-component-mail`, `-p camel-language-simple`, `-p camel-core`
  (plus the `camel-core` hexagonal-boundary lane and the `camel-test` sql
  deadline lane); the workspace builds.
- The consumer audit is recorded: every primary-sensitive `CamelError` match is
  either routed through `primary()` or documented as unaffected.

## Risk budget

- Smallest public-surface change that satisfies the ruling: one variant, one
  builder, two accessors, delegation in classification/matching.
- Out of bounds: changing `PipelineOutcome`, adding `TransactionError` variants,
  changing `on_exceptions` kind vocabulary, and segment/sql behavior.
- The carry is additive. Outside `camel-api` existing matches keep compiling
  because `CamelError` is `#[non_exhaustive]`; inside `camel-api` the exhaustive
  `Clone` and `variant_name()` arms are expected to fail compilation until the
  new arms land (by design).
