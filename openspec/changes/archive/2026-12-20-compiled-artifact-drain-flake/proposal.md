# Proposal: compiled-artifact-drain-flake

## Why

`route_server_drains_inflight_request` (crates/camel-cli/tests/compiled_artifact_test.rs:3270,
bd rc-lhxsv) flaked once under parallel sweep load: the in-flight request got
200 with an empty body instead of the gate body. The test passed in isolation
and its WS twin passed in the same sweep.

The audit (design.md) traced the empty body to a static code path: when the
route's embedded `poll_enrich` gate timeout (20 s, artifact-side clock) fires,
the default enrichment strategy passes the exchange through unchanged, the GET
request body (empty) becomes the reply, and the listener answers 200 with an
empty body. The parent's gate write is coupled to that 20 s window through
stdout marker capture plus a fixed 2500 ms sleep; under sweep load the parent
lag can exceed the window. The failure is a test-determinism defect, not a
production bug: every production budget behaved as specified.

## What Changes

- Test-only rework of `drain_inflight_flow` in
  crates/camel-cli/tests/compiled_artifact_test.rs:
  - Fixture route (`gate_rest_doc`): the single `poll_enrich` gate timeout
    raised 20000 -> 60000 ms so the deadline is unreachable before the
    consumer wall or process exit; every timing breach fails loudly (408 /
    dropped connection / 503-class) instead of returning a silent
    200-empty reply.
  - Fixture drain budget raised 8000 -> 25000 ms; the comment restated to
    the two-clock model (each route stop and the listener settlement each
    get the budget as sequential failure-guard windows).
  - Gate publication made atomic: write `gate.tmp`, then same-directory
    `std::fs::rename` onto `gate` (the `fileName=gate` filter never
    matches the temp name). Closes the partial-file race where the
    unlocked poller reads an empty gate.
  - New post-ack barrier: wait for the `direct consumer stopped` marker
    of the `direct:slow` intake (child spawned with
    `RUST_LOG=info,camel_component_direct=debug`; marker emitted after
    intake cancellation completed, before the route-stop drain wait
    finishes) before publishing the gate, proving the reply is produced
    after intake cancellation, inside the shutdown sequence. The fixed
    2500 ms sleep
    and its stale `allow-test-sleep` comment (`drain_timeout_ms=1000`)
    are removed with it.
- Sibling audit recorded: `drain_backpressure_flow` (kernel-buffer bound,
  no clock coupling) and `ws_drain_flow` (fixed-delay route, no gate; can
  still red via its 5 s socket read timeout or pass vacuously under
  extreme lag — out of scope) do not share the failing mechanism and stay
  untouched.
- No production code changes. Assertion strength unchanged: the in-flight
  response must still carry the gate body.

## Acceptance criteria

- The flow's timing-critical chain has no fixed sleep; the partial-file
  race is closed by atomic gate publication; the poll deadline is
  unreachable before the consumer wall or process exit.
- `cargo test -p camel-cli --test compiled_artifact_test route_server_drains_inflight_request`
  passes 10+ consecutive iterations under artificial CPU load; the full
  `compiled_artifact_test` binary passes once.
- The drain-response assertion (gate body equality) is not weakened; the
  rc-t1x40 intent (exchange in flight at SIGTERM, reply produced after
  intake cancellation, bounded by the route-stop and settlement budgets)
  is preserved and documented.
- Gates: clippy `-p camel-cli --all-targets -D warnings`, fmt, lint-unwrap,
  lint-test-sleep, lint-unbounded-wait, gates-local sweep, openspec validate.

## Risk budget

- In scope: the one test flow, its fixture documents and config constants,
  comments. Out of scope: production drain/timeout semantics, the WS twin
  and backpressure flows, lane definitions, CI.
- Residual risk: parent lag beyond ~29 s pushes HTTP handler completion
  past the hard 30 s consumer wall (production const, not
  fixture-configurable; it bounds handler completion, not socket
  delivery); the test then fails loudly with a 408-class error instead
  of passing vacuously.

Refs: bd rc-lhxsv (discovered-from rc-93ln2), rc-t1x40, rc-vviig.
