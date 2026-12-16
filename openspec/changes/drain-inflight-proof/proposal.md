# Proposal: drain-inflight-proof

## Why

`route_server_drains_inflight_request` proves "SIGTERM landed while the
exchange was in flight" with a wall-clock ordering window over a fixed-sleep
slow handler. Under evidence-squeeze load the artifact's own signal-ack line
can land after the fixed delay elapsed: the shutdown is then idle and the run
is an honest red (bd rc-t1x40, run-D-3 delta 25.38 s >= the 25 s window; the
10 s-era variant red the same way). The window is structurally bounded by the
delay, and the delay is bounded by camel-http's hard 30 s
`CONSUMER_REQUEST_TIMEOUT` — no wall-clock window of this shape can be both
non-vacuous and squeeze-stable. The fix is to stop racing wall-clock: gate
the response on an event the parent causes *after* the artifact acknowledges
the signal (e_opus ruling 2026-12-15, Q1 shape A / Q2 design — design
authority for this change).

## What Changes

- Amend ONLY the HTTP drain test in
  `crates/camel-cli/tests/compiled_artifact_test.rs`:
  the in-flight exchange now blocks in a `poll_enrich` on a gate file that
  the parent writes only after observing `Received SIGTERM`; the response
  body must equal the gate value.
- Remove the fixed-sleep delay from this test (the `delay`-step slow doc
  stays for the backpressure flow, which stalls on kernel buffers, not on a
  sleep).
- Delete every wall-clock ordering/timestamp check from the flow (none of
  the 727-era timestamp machinery ever landed on main; the new flow simply
  carries none).
- Embed an explicit `drain_timeout_ms = 8000` via `Camel.toml` so the
  timeout bound holds: 20 s gate + 8 s drain = 28 s < 30 s consumer timeout.
- Evidence: red-side run on the pre-fix reference, M2 + drop mutation
  proofs, 23-run load evidence (3 fulld + 10 famA 4-core + 10 famC 1-core,
  every run counts, any red blocks).
- Out of scope: the WebSocket drain test (separate step, only if its
  evidence races); any `src/` change (none lands; mutation probes are
  applied and reverted without committing).

## Acceptance criteria

- Feasibility probe passes: `poll_enrich: file:<dir>?fileName=gate&delay=100`
  with a 20 000 ms timeout compiles, deploys, and drives a compiled artifact
  (DONE pre-spec: 3/3 green isolated, 5.5/7.8/8.4 s; verdict FEASIBLE — the
  ruling's Q3 fallback is not invoked).
- The event-gated test is green isolated and stays green across the 23-run
  evidence protocol; any red parks the mission with the log.
- Red side: the new test reds on the pre-fix reference commit under the
  constructed run-D-grade squeeze (log + exit code attached).
- M2 mutation (`drain_timeout_ms=1000`) reds; the drop probe (in-flight
  exchange dropped at shutdown) reds assertion (a); exact mutations and exit
  codes recorded.
- `cargo test -p camel-cli --no-default-features --features
  flavor-regular,exec` green; clippy both camel-cli forms, fmt, and the
  named xtask lints pass; `openspec validate` passes.

## Risk budget

- A red run in the 23-run evidence is a BLOCK (park with log and measured
  data), not a retry: the evidence rule from the simplify ruling holds.
- If shutdown stopping `poll_enrich` makes the in-flight request return
  empty, that is a real drain bug: file a separate bd and do not weaken the
  test (ruling Q2.6).
- Affected crates: `camel-cli` (tests only). Bd: rc-t1x40 (discovered-from
  rc-vviig).
