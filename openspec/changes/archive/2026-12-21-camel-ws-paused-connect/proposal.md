# Proposal: camel-ws-paused-connect

## Why

CI Weekly run 50733016322 (2026-12-21) failed its only red leg, `Unit Tests
(macos-latest, weekly)`: `camel-component-ws --lib` 200 passed / 1 failed —
`client_consumer::tests::pending_delivery_skips_heartbeat_tick` panicked at
`client_consumer_tests.rs:2045` with `start must succeed:
ProcessorError("WebSocket connect timeout (500ms) to ws://127.0.0.1:50718/")`.

The 9 `#[tokio::test(start_paused = true)]` tests in `client_consumer_tests.rs`
bring up a REAL loopback TCP + WS handshake inside paused time. With a paused
clock, tokio auto-advances virtual time to the earliest timer whenever all
tasks park on I/O; on a slower macOS runner the handshake is still in flight
when the consumer's internal 500 ms connect-timeout timer fires. Linux passes;
macOS flakes under load. The same auto-advance race applies to the gated
reconnect handshakes that three of these tests wait on. bd: **rc-h8ol3**.

## What Changes

- Test-only, one file: `crates/components/camel-ws/src/client_consumer_tests.rs`
  (test module included via `#[path]` from `client_consumer.rs:606`; the
  production file is untouched).
- The 9 paused tests stop running network bring-up under paused time:
  `#[tokio::test]` (real clock) performs `consumer.start(ctx)` and the gated
  reconnect handshakes, then `tokio::time::pause()` is called before the
  deterministic `step()`/paused-time assertions, and `tokio::time::resume()`
  is called around waits for real handshake completions. Tokio semantics
  verified from source 1.54.1 (see design.md).
- Test names and every assertion (pending-delivery order, heartbeat tick
  gating, idle windows, virtual-time windows, log capture) stay intact.
- Explicitly excluded: production code, `#[ignore]` additions, assertion
  weakening, canon spec changes.

## Acceptance criteria

- All 9 tests keep their names and assertion sets (diff shows only
  attribute + clock-control insertions).
- `cargo test -p camel-component-ws --lib` green with 201 lib tests
  (before: 201 collected, 1 flaky-fail observed on macOS CI).
- The fixed test passes a local stress loop (20 runs).
- No new `#[ignore]`; `cargo clippy -p camel-component-ws --all-targets
  -- -D warnings` and `cargo fmt --check --all` clean.
- Gate sweep `bash scripts/gates-local.sh` exit 0 (or N/A/pre-existing
  exemptions enumerated).

## Risk budget

Acceptable: mechanical attribute/clock-control edits may need per-test
placement adjustments discovered by test runs. Out of bounds: any production
behavior change, retry/sleep-poking flake masks, quarantining tests.

## Spec impact

Test-harness determinism only. Canon `openspec/specs/ws-component/spec.md`
heartbeat/idle scenarios and `openspec/specs/test-determinism/spec.md` pin
paused-time-driven assertions with real loopback servers — both preserved; no
requirement or scenario moves → `skip_specs: true` (reason in .openspec.yaml
and design.md).
