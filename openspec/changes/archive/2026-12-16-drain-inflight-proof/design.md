# Design: drain-inflight-proof

Design authority: e_opus ruling 2026-12-15
(`.opencode/fleet/inbox/reference/ruling-eopus-rc-t1x40-2026-12-15.md`),
followed verbatim. This document copies the ruling's Q2 contract and records
the probe-verified additions the contract forces.

## Approach (ruling Q2 contract + probe-verified mechanics)

The exchange is provably in flight because it is BLOCKED on an event the
parent causes after the artifact acknowledges the signal. Route
(`slow_rest_doc`'s role, HTTP drain test only):

```yaml
steps:
  - log: "slow-enter"
  - poll_enrich:
      uri: "file:<gate-dir>?fileName=gate&delay=100"
      timeout: 20000
  - convert_body_to: text
  - log: "slow-exit"
```

Parent sequence: request thread (35 s read timeout) → wait `slow-enter`
(20 s) → `kill -TERM` → wait `Received SIGTERM` (20 s) → sleep 2 500 ms →
write a fresh nanosecond value into `<gate-dir>/gate` → assert.

Assertions, each an event the parent caused (no wall-clock window):
(a) response 200 and body EXACTLY equals the gate value — proves the
exchange finished after the artifact acknowledged the signal;
(b) exit 0 within 30 s and the exact completed route report — in-budget
drain delivery is implied by (a): budget expiry 503s the exchange (M2
evidence, archived `probe-M2.log`);
(c) no `Received SIGTERM`/`slow-exit` timestamp checks anywhere. Scheduling
lag can only make the run slower; it cannot make it red falsely. Keep the
squeeze as is.

### Probe-verified additions to the ruling's route (recorded deviations)

1. `convert_body_to: text` after the poll (ruling route has no such step).
   `poll_enrich` hands the route a `Body::Stream` file exchange;
   `JsonDataFormat::marshal` rejects `Body::Stream` ("add 'stream_cache' or
   'convert_body_to' before this step") and passes `Body::Text` through
   VERBATIM — so the response body is byte-identical to the gate file, which
   is exactly the ruling's "the body comes from the gate file" /
   "body equals that value". Verified in the feasibility probe.
2. Post-ack 2 500 ms delay before the gate write (ruling sequence writes
   "only then", i.e. after the ack; the delay schedules, it never asserts
   wall-clock). Forced by the mission's M2 non-vacuousness requirement
   (proposal acceptance: `drain_timeout_ms=1000` must red): with an
   immediate write the exchange completes ~0.2 s post-ack and the mutation
   would expire AFTER completion — M2 could not red deterministically.
   Ruling Q2.7's "no gate window" governs the green path, which the delay
   only schedules, never asserts. 2.5 s > 1 s budget + route-stop jitter
   keeps M2 red honest, while every honest completion path stays green
   (drain 8 s > 2.5 s + pickup).

### Timeout bound (ruling Q2.4 — mission contract arithmetic)

- Gate (`poll_enrich`) timeout: 20 000 ms.
- Drain budget: embedded `drain_timeout_ms = 8000` via `Camel.toml`
  (config-embedding helper, same surface the 727 amendment used).
- Bound: 20 s gate + 8 s drain = 28 s < 30 s
  `CONSUMER_REQUEST_TIMEOUT` (camel-http lib.rs:1534, hard).
- Worst honest request lifetime ≈ 20 s ack bound + 2.5 s delay + pickup
  ≈ 22.7 s < 30 s. Gate never opens → `FilePollingConsumer::receive`
  returns None at the deadline → default `useEnrichedBody` strategy passes
  the (empty) body through → honest red on (a).

### Shutdown interactions (probed, no src change)

`Received SIGTERM` → `boot_handle.shutdown` (`StopRoute` carries
`stop_budget = drain_timeout_ms`) → `settle_all(drain_timeout_ms)` waits for
in-flight responses. The in-flight `poll_enrich` receive loops on
`tokio::time::sleep_until` + filesystem scans and is not cancelled by
context stop; the probe observed `slow-exit` at +2.53 s post-ack during
active shutdown. Ruling Q2.6: if a future change makes shutdown stop the
poll and return empty, that is a real drain bug — separate bd, no test
weakening.

## Affected crates

- `camel-cli`: `crates/camel-cli/tests/compiled_artifact_test.rs` only.

## Architecture boundaries

No production surface changes. The test composes existing YAML DSL verbs
(`poll_enrich`, `convert_body_to`) and the existing file component polling
consumer (`FilePollingConsumer`, camel-file) inside the compiled-artifact
battery; the compile policy already accepts static `poll_enrich` URIs.

## Red side (ruling Q2.5)

Pre-fix reference: commit `4d4afc035` — parent of `a7a194ee2`, the "None
cliffs" fix named by bd rc-t1x40 (both 727-era commits are test-only and
never landed on main, so main is the pre-fix runtime class; `4d4afc035` is
the exact pre-fix state). Method: apply the new test diff onto a scratch
worktree at that commit, run under the constructed run-D-grade squeeze
(2 pinned cores, 10 busy-loop hogs, full compiled_artifact target,
`--test-threads=12` — the shape that produced the archived reds), attach the
red log and exit code. A green-only red-side attempt parks the mission with
the data (mission constraint).

## Mutation proof (ruling Q2.7)

- M2: scratch copy with `drain_timeout_ms = 1000` → the drain test must red
  (budget expiry 503s the still-waiting exchange). Record exit code; revert.
- Drop probe: mutate `ServerRegistry::settle_all`
  (crates/components/camel-http/src/lib.rs) to return immediately, so the
  in-flight exchange is dropped at shutdown → assertion (a) must red
  (None/EOF). Record exit code; revert. No src change lands on the branch.

## Evidence protocol (mission constraint — unchanged from 727)

23 runs, every run counts, no retries, any red blocks (park with log +
measured data): 3 × fulld (2 pinned cores, 10 hogs, full target,
`--test-threads=12`), 10 × famA (4 cores, 8 hogs, `route_server` filter,
`--test-threads=4`), 10 × famC (1 core, 10 hogs, `route_server` filter,
`--test-threads=4`). Foreign concurrency during a run → contaminated run,
renamed and re-run (sidecar monitor, same as the 727 protocol). WS drain
test race: observed note-only (out of scope).

## Phases (optional)

Single-phase change: one coherent slice (amend the test, prove it red and
non-vacuous, run the evidence).
