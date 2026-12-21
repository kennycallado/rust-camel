# Design: validator-reseed-cache-desync

## Approach

Change one error branch in `XsdBridgeBackend::reseed_with_channel`
(`crates/components/camel-validator/src/xsd_bridge.rs`, around L593-601). In the existing
`if let Err(e) = outcome` arm, add `self.schemas.clear()` beside the existing metric and log, then
keep `return Err(e)` unchanged. The error is not remapped or wrapped, so its variant, message,
source (tonic `Status` included), and `is_transport_retryable` classification stay exact. Both
reseed paths share the clear and one `error!` line; the metric (`e:validator:reconnect-reseed`) is
emitted once only when observability is configured.

Only `launch_and_seed` stops the failed replacement process, sets `BridgeState::Degraded`, leaves
the channel unpublished, and leaves the generation unchanged. The detached `on_reconnect` path
performs none of those lifecycle actions and creates no new generation.

Clearing the whole `schemas` `DashMap` uses the existing full-clear eviction model (capacity
eviction and `set_schema_cache_max_entries`); it adds no locks, retries, or configuration. Removing
only the failing entry is rejected: an acknowledged prefix belongs to a stopped process, and the
reconnect path can leave partial live-bridge state where a local hit would mask an unregistered
schema. Refusals are untouched: the memo survives a failed launch/publication; existing clearing rules
(successful generation publication, combined-bound eviction, limit shrink) are unchanged.

After failed launch, `ensure_bridge_ready` publishes an empty generation. A detached failure
leaves the generation published; fresh registrations may enter the cache and replay later.
`compiled.rs::validate_xml` registers each complete schema set before validation.

### Test seams

Extend `MockRpc` in `xsd_bridge.rs` tests with two small seams:

- **Ordinal partial failure:** script register outcomes by global call ordinal, not schema id, so
  two retained schemas deterministically acknowledge call 1 and fail call 2 regardless of DashMap
  order. Keep `MockRpc::new` all-success.
- **State-aware validate tracking:** record schema ids acknowledged on the current mock process
  (reset when simulating a new process); `validate_with` errors on an unregistered schema id.

### Exact tests (one implementation task)

1. `reseed_partial_failure_clears_cache_keeps_error_logs_once`: retain two sets, fail register
   call 2 with a tonic `Unavailable` source, run `reseed_with_channel` with a counting test
   `RuntimeObservability`. Use the shared `traced_log_capture` harness pattern
   (`#[traced_test]`, `camel_component_api::test_support::log_capture::traced::{lock_log_capture,
   clear_captured_logs, captured_records_containing}`; enable the existing `traced-test-capture`
   feature on the validator's `camel-component-api` dev-dependency). Assert call 1 was acked, the
   returned error keeps exact status/source and retryability, `schemas` is empty, one
   `e:validator:reconnect-reseed` metric was recorded, and exactly one `ERROR` record contains
   `"re-seed schema failed after reconnect"` with `schema_id` and `error` fields.
2. `reconnect_reseed_failure_clears_without_lifecycle_or_generation_change`: published generation
   1; drive detached `on_reconnect` with ordinal failure at call 2; wait deadline-bounded until
   the cache is empty; assert generation stays 1, the published channel and `Ready` state stay
   unchanged, and no stop/`Degraded` path runs.
3. Update `generations::failed_reseed_unpublishes_and_next_call_reseeds`: use the existing
   `GatedRpc` with `fail_call == 2` (unique retained schemas, call 1 acknowledged, call 2 fails
   with its existing tonic `Unavailable` error) and captured-log observability; assert the exact
   original error/message/tonic source/retryability, exactly one scoped `ERROR` record, the
   configured metric once, `schemas` is empty, `Degraded`, stop, unpublished-channel, and
   generation-unchanged effects; next `ensure_bridge_ready` reaches generation 2 with zero
   replay register RPCs (total 2 calls, one ack). Add `#[tracing_test::traced_test]` above
   `#[tokio::test]` on this and the other captured-log tests (tests 1 and 2).
4. Update only the failed branch of `generations::cached_register_waits_for_successful_generation`:
   the cleared empty reseed publishes generation 2 before the gated on-demand register; assert it
   is pending and then succeeds (launch/registration counts stay 2/2). Success branch unchanged.
5. `cleared_reseed_registers_on_demand_before_validate`: use a root+child schema set; after failed
   reseed/clear and ready generation 2 the state-aware mock has no registered ids; `validate`
   errors, one `register` RPC request carries root and child virtual paths, then `validate`
   succeeds. Existing `compiled::tests::xsd_bridge_register_error_propagates_on_validate` covers
   register-before-validate order.
6. `failed_launch_preserves_refusal_memo_until_successful_publication`: memoize a deterministic
   `COMPILATION_FAILED` under generation 1; fail a restart reseed before publication; assert the
    typed refusal remains in `refusals[(schema_id, 1)]` by direct inspection, without calling
    public `register`; explicitly publish generation 2, assert the memo is empty, then assert
    `register` sends one RPC.

## Affected crates

- `camel-component-validator`: `src/xsd_bridge.rs` (error branch, comments, test seams/tests),
  `Cargo.toml` (dev-only `traced-test-capture` feature), and `CONTEXT.md` (failed-reseed rule).

## Architecture boundaries

Components layer only, inside `XsdBridgeBackend` behind the unchanged `XsdBridge` trait. No
Runtime, DSL, Services, Languages, or Functions changes; no data/control plane change. ADR-0012
governs the unchanged error metric/log boundary; schema-set identity and replay stay in the
`xsd-schema-set` spec.

## Probe evidence (before edits, worktree WT)

Baseline `/home/shared/tmp/792-baseline.log`: lib `198 passed; 0 failed`, `tests/http_status.rs`
`3 passed`, `tests/yaml_dsl_e2e.rs` `1 passed`, doc-tests `0 passed`.

Direct execution of the existing baseline-built binary at
`/home/shared/tmp/validator-reseed-cache-desync/target/debug/build/camel-component-validator/9d9014a0135332ef/out/camel_component_validator-9d9014a0135332ef`
(cargo was blocked on a concurrent workspace build's target lock):

- `<BIN> xsd_bridge::tests::generations::failed_reseed_unpublishes_and_next_call_reseeds --exact --nocapture` -> `1 passed`, exit 0; currently asserts `backend.schemas.len() == 2` after failed reseed and replay acks `xsd-a`, `xsd-b` on recovery.
- `<BIN> xsd_bridge::tests::generations::cached_register_waits_for_successful_generation --exact --nocapture` -> `1 passed`, exit 0.
- `<BIN> xsd_bridge::tests::reseed_ --nocapture` -> `2 passed`, exit 0.
- `<BIN> xsd_bridge::tests::refusal_cache:: --nocapture` -> `9 passed`, exit 0.
- `<BIN> compiled::tests::xsd_bridge_register_error_propagates_on_validate --exact --nocapture` -> `1 passed`, exit 0.

## Alternatives considered

- Clear only the failing schema id: rejected; the acknowledged prefix belongs to a stopped
  process and the failed snapshot can remain partly poisoned.
- Keep the snapshot and retry replay on every launch: rejected; a repeatedly failing set prevents
  `Ready` indefinitely and stale local hits can mask missing schemas.
- Add an epoch/lock guard around the clear: rejected; `launch_and_seed` already serializes through
  `start_lock`, and the existing full-clear model needs no new synchronization.
