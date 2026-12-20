# Design: compiled-artifact-drain-flake

Audit and fix design for the `route_server_drains_inflight_request` flake
(bd rc-lhxsv). Test-only; `skip_specs: true`. Revised after spec-bless
round 1 (BLESS-WITH-FIXES, 4 findings adopted: two root-cause mechanisms,
single-gate fix, atomic gate publication, narrowed evidence claims).

## 1. Failure audit

### 1.1 Observed failure

Sweep load (mission 757 gates-local, 17.5G mem peak): the in-flight request
returned `Ok(Some((200, "")))` — 200 with an empty body — instead of 200 with
the gate body. Isolated rerun passed (14.2 s); the WS twin passed in the same
sweep.

### 1.2 Code path that produces 200 + empty body

Every step verified in source at base 42f85fa9b:

1. Fixture route (`gate_rest_doc`, compiled_artifact_test.rs:3078):
   `log slow-enter` -> `poll_enrich(file:<gate_dir>?fileName=gate&delay=100,
   timeout: 20000)` -> `convert_body_to: text` -> `log slow-exit`.
2. `poll_enrich` compiles to `PollEnrichService` with
   `timeout = Duration::from_millis(timeout_ms)` (camel-core
   lifecycle/adapters/step_compilers/transforms.rs:70).
3. `PollEnrichService::call` runs `guard.receive(timeout).await?`; on `None`
   it calls `strategy.on_no_poll(original)` (camel-processor
   src/content_enricher.rs:96).
4. The fixture sets no strategy; the default `on_no_poll` passes the
   original exchange through unchanged (camel-processor
   src/enrichment_strategy.rs:19-23, Camel 4.x passthrough semantics).
5. The original exchange is a GET `/api/slow` request: its body is empty.
   `convert_body_to: text` turns it into an empty text body; the route
   completes; the REST listener answers **200 with an empty body**.

A 200-empty reply means the exchange left `poll_enrich` with no gate value.
Two independent mechanisms do that (1.3, 1.4). It is not a drain-abort
effect: a drain-window expiry ends the process and the client sees a dropped
connection (the `got None` mode of rc-vviig); cancelled dispatches answer
503 (camel-http lib.rs:3776/3820; the rc-t1x40 M2 probes).

### 1.3 Mechanism P1 — partial-file race (primary suspect)

The parent publishes the gate with `std::fs::write`: open
CREATE|TRUNCATE, write_all, close — NOT atomic. The fixture uses the
default `readLock=None` (camel-file lib.rs:766), so the unlocked poller can
scan the gate file after creation but before the content lands, open it,
and read an EMPTY body (poll_logic.rs:295-321: the None lock is a no-op,
then the file is read). `Ok(Some(<empty>))` aggregates an empty body over
the GET body (empty) -> same 200-empty reply, same assertion failure.

This needs no budget breach at all: a microsecond-scale create-to-write
window, hit once when the parent thread is preempted under sweep load and
never in isolation. Candidate PRIMARY cause of the mission-757 instance.

### 1.4 Mechanism P2 — poll-deadline + parent-lag chain

`FilePollingConsumer::receive` returns `Ok(None)` only at its own deadline
(camel-file polling_consumer.rs:57-91). Current flow
(drain_inflight_flow, :3164-3259):

```
exchange enters gate step at T0 (artifact clock)
parent observes `slow-enter` ............ lag S1 (stdout capture)
parent sends SIGTERM .................... T0 + S1 (real)
artifact acks `Received SIGTERM` ........ + delta (signal handling)
parent observes ack ..................... lag S2 (stdout capture)
parent thread::sleep(2500 ms) ........... rc-t1x40-era fixed delay
parent writes gate file ................. ack + S2 + 2500 + write
poll deadline fires ..................... T0 + 20000
```

With S1 + S2 + 2500 + write + poll > 20000 while the process is still
alive, the deadline fires first -> default passthrough -> 200 empty body.
rc-t1x40's load evidence measured a 25.38 s marker->consumption delta once
in three squeezed runs, so the band is reachable at sweep load.

The stale `allow-test-sleep` comment at :3212 (`drain_timeout_ms=1000` /
"1 s budget") is stale at birth: commit 40f2caf5f introduced both the 8000
ms `DRAIN_CONFIG_TOML` and that comment; the 1000 ms figure describes the
rc-t1x40 M2 evidence probes, not this flow. The rc-t1x40 INTENT survives in
the flow's structure: the gate file must not exist before the SIGTERM ack
(so the exchange is provably in flight at signal time and the reply is
provably produced after the signal), and the gate write must land inside
the drain windows.

**Reproduction status:** the inserted-delay scratch run (section 4)
reproduces the SYMPTOM through P2 deterministically; it does not uniquely
identify which mechanism fired in the mission-757 sweep. The fix removes
both.

### 1.5 Where drain_timeout_ms actually applies (two clocks, not one)

`drain_timeout_ms` bounds EACH route stop and, separately, the listener
settlement — not one clock starting at the ack:

- context stop sends `StopRoute { stop_budget: Some(drain_budget) }` per
  route (camel-core lifecycle/application/context_lifecycle.rs:264-273);
  the route-stop drain wait is deadline-bounded
  (lifecycle/adapters/consumer_management.rs:776-804).
- listener settlement gets its own bounded window afterwards:
  `settle_all(drain_timeout_ms)` (camel-cli src/commands/run.rs:655-665),
  started after `boot_handle.shutdown` (ctx stop) completes.

The hard wall stays: `CONSUMER_REQUEST_TIMEOUT = 30 s` (camel-http
lib.rs:1537, axum TimeoutLayer -> 408) bounds the inbound HANDLER, not
socket egress; socket delivery completes under the listeners' graceful
shutdown inside the settle window.

### 1.6 Why this is not a production bug

- The poll deadline and passthrough-on-timeout are the documented default
  strategy semantics (Camel 4.x parity, enrichment_strategy.rs).
- The drain budgets, settle_all, consumer 30 s wall and 503-on-cancel paths
  behaved as specified; the reply carries whatever body the route produced.
- A partial file being readable is a consequence of the TEST's non-atomic
  `fs::write` plus `readLock=None` defaults, not a production defect.
- Changing poll-enrich timeout semantics or consumer wall would be a
  production contract change, out of this mission's scope.

## 2. Sibling audit (deliverable: shared-pattern tests)

- `route_server_drains_backpressured_client` (`drain_backpressure_flow`,
  :3326): no gate file, no fixed sleep; the stall is proven by kernel
  buffer arithmetic (tcp_wmem max + pinned rcvbuf < 8 MiB body,
  machine-checked at :3337). Timeouts are failure guards, not
  synchronization. No shared mechanism. Untouched.
- `route_server_drains_inflight_ws_exchange` (`ws_drain_flow`, :3616):
  fixed 3 s delay route, default 10 s drain budget, no gate file, no
  sleep. It has NO wrong-body path (the reply body is a `set_body`
  literal), so the 200-empty mechanisms cannot fire there. Narrowed claim
  per bless round 1: it CAN still fail red under load — the raw socket
  carries a 5 s read timeout (compiled_artifact_test.rs:3547), so slow
  post-signal delivery breaches it — and if parent lag exceeds 3 s the
  echo completes pre-signal and the test passes without exercising the
  drain (vacuous pass). Both behaviors are out of this mission's scope;
  recorded as residual risk, flow untouched.
- Other `spawn_drained`/`wait_for_marker` users (serve/grpc/sealed/signal
  flows): their marker waits are readiness guards with 60 s bounds, not
  post-ack gate writes. No shared mechanism.

## 3. Fix design: deterministic single-gate flow (test-only)

Simplified from the round-1 two-gate cascade per bless finding 2: a single
gate with an unreachable deadline has the same post-ack ordering and removes
the same 20 s deadline, with a smaller diff.

### 3.1 Fixture route change

`gate_rest_doc`: `poll_enrich` timeout 20000 -> **60000** (same single
gate, `fileName=gate&delay=100`). The 60 s deadline is unreachable before
the process exits or the consumer wall fires, which closes the P2
200-empty band: every timing breach now surfaces as 408 / dropped
connection / 503-class — loud, never a silent empty-200.

### 3.2 Fixture config change

`DRAIN_CONFIG_TOML` 8000 -> **25000** ms, and the comment rewritten to the
two-clock model (1.5): 25000 ms bounds each route-stop drain wait AND the
listener settlement, as sequential failure-guard windows; the pass path
completes well inside the 30 s consumer wall.

### 3.3 Flow change (drain_inflight_flow)

1. wait `slow-enter` (20 s guard, unchanged) — exchange provably parked in
   the gate receive.
2. send SIGTERM (unchanged position: immediately after the marker).
3. wait `Received SIGTERM` (guard 20 s -> 30 s; load headroom).
4. NEW barrier: wait `direct consumer stopped` (guard 30 s). The child is
   spawned with `RUST_LOG=info,camel_component_direct=debug` via the
   existing `spawn_child` envs slice (RUST_LOG reaches the artifact's
   EnvFilter, camel-config src/context_ext.rs:961/1087; `scrub_camel_env`
   only strips `CAMEL_*`). The marker is emitted by the `direct:slow`
   consumer task when it observes the route-stop cancellation
   (camel-direct lib.rs:357), i.e. AFTER intake cancellation completed and
   before the consumer join returns. What the marker PROVES (bless
   round-3 finding 1, narrowed): the reply's completion happens after
   intake cancellation — inside the shutdown sequence, on the in-flight
   pipeline task whose token the route stop only cancels past the drain
   grace. What it does NOT prove: that the drain counter observed the
   exchange before completion (the marker logs before the consumer join
   returns; the exchange can complete before the first
   `drain_in_flight` check, consumer_management.rs:804-835). No marker
   after a nonzero drain count exists at INFO level; adding one would be
   a production change (rejected). The acceptance criterion is therefore:
   exchange completes after intake cancellation; the route-stop budget
   and the settlement window are the failure guards that bound the
   completion and the egress. (`Route stopped` at :927 would be circular:
   it logs after the drain wait.)
5. publish the gate ATOMICALLY: write `gate.tmp` (same directory) then
   `std::fs::rename` onto `gate`. Same-directory rename is atomic on
   POSIX; the `fileName=gate` filter never matches `gate.tmp`, so the
   poller can only ever observe the complete file. Closes P1.
6. assertion unchanged: client gets 200 with the gate body; exit 0; report
   exactly completed. The fixed 2500 ms sleep and its stale
   `allow-test-sleep` comment are removed — the ordering proof is the
   barrier wait, not a delay.

### 3.4 Lag bounds, before/after

| bound | before | after |
|---|---|---|
| partial-file race window | microsecond-scale, present | closed by rename publish |
| poll-deadline 200-empty band | > ~17.5 s total lag | closed (deadline unreachable) |
| post-barrier completion window | n/a (sleep 2500 ms, ack lag < ~5.4 s) | SHARED deadline, not a hard cutoff: route-stop entry + 25000 ms is the shared budget across consumer join (which gets ~500 ms extra join grace, `CONSUMER_STOP_JOIN_GRACE`, consumer_management.rs:789-796), the drain-wait check, and the pipeline join; an exchange completing within the join grace still delivers 200 (the drain check runs after the join and sees the counter already 0); only completion past deadline+grace reaches the drain-timeout path (warning -> pipeline token cancelled -> 503/None, loud) |
| barrier marker capture lag | n/a | red bound: 30 s guard (a failure guard, not a pass bound) |
| ack capture lag | red bound 20 s | red bound 30 s |
| entry->response total lag (S1 + S2) | < ~19.7 s | < 30 s to HTTP handler completion (consumer wall; it bounds the handler, NOT socket delivery — egress completes under the listener settlement window) |
| fixed sleep in the chain | 2500 ms | none |

Exit-guard note: `wait_exit_code(30 s)` runs only after the response
assertion passed; on pathological paths the assertion fails first, so the
30 s guard never has to cover the full worst-case teardown.

Reference sample relabeled (bless round 2): rc-t1x40's 25.38 s delta is an
entry-to-SIGTERM consumption lag under run-D squeeze (a component of S1),
not an end-to-end pass bound.

### 3.5 rc-t1x40 intent preservation

- The exchange is still provably in flight when SIGTERM lands (`slow-enter`
  observed before the signal; the exchange is parked in a receive).
- The reply is still provably produced after the signal and after intake
  cancellation: the gate is published only after the `direct consumer
  stopped` marker was observed, and it appears atomically, so the
  exchange cannot complete before or outside the shutdown sequence. The
  route-stop budget and the settlement window are the failure guards
  that bound completion and egress (bless round-3 narrowing: the barrier
  proves completion after intake cancellation, not that the drain
  counter observed the exchange).
- No assertion is weakened: the in-flight response must carry the gate
  body exactly; the report must be the exact completed report; exit 0.
- No `allow-test-sleep` remains in the flow; the stale comment goes with
  the sleep. lint-test-sleep / lint-unbounded-wait stay clean: every
  Rust-side wait keeps an explicit bound (20/30/35 s guards, bounded recv).

## 4. Evidence

1. Static chain: sections 1.2-1.5 (file:line for every hop).
2. Deterministic pre-fix reproduction — DONE (2026-12-19, base 42f85fa9b +
   a temporary, reverted 21 s parent delay before `send_signal`; log kept
   at /home/shared/tmp/compiled-artifact-drain-flake/evidence/prefix-repro.log):
   - artifact log (saved run): `slow-enter` 21:52:29.302695 -> `slow-exit`
     21:52:49.304121 — exactly the 20000 ms poll deadline; the route
     completed with the passthrough body BEFORE the signal landed
     (SIGTERM afterwards).
   - panic: `crates/camel-cli/tests/compiled_artifact_test.rs:2601:19:
     listener flow failed: in-flight request must complete 200 with the
     gate body inside the drain budget, got Some((200, "")) (expected
     "drain-gate-1797717172809290776")` — the exact failure site and text
     reported in bd rc-lhxsv.
   - scope of the proof (bless round 1): this reproduces the P2 symptom
     deterministically; it does not uniquely identify the sweep instance's
     mechanism (P1 needs no large lag). Both are fixed.
3. Post-fix load evidence: 10+ iterations of
   `cargo test -p camel-cli --test compiled_artifact_test route_server_drains_inflight_request`
   under artificial CPU load (32-way spinner + concurrent compile); one
   full `cargo test -p camel-cli --test compiled_artifact_test` run.
4. Gates: the mission gate list (clippy -p camel-cli --all-targets, fmt,
   lint-unwrap, lint-test-sleep, gates-local, openspec validate).

## 5. Alternatives rejected

- **Two-gate cascade** (round-1 draft): dropped per bless finding 2 — a
  single 60 s gate gives the same tolerance with a smaller diff.
- **Widen single-gate budgets only, keep the sleep** (poll 20->25 s, drain
  ->25 s): keeps a red band at >25 s lag; rc-t1x40 already measured
  25.38 s, and P1 stays open without atomic publication.
- **Filesystem markers instead of stdout**: does not help — the artifact
  clocks run from step entry/signal, not from parent observation; only the
  parent's own wake latency would shrink, and the fixed deadlines remain.
- **Production ack-file hook** (artifact writes a file on SIGTERM): a
  production behavior change for test convenience; rejected.
- **Raise CONSUMER_REQUEST_TIMEOUT per artifact**: hard production const
  (audit 2026-08-31 F2-1, anti-starvation); not fixture-configurable.
- **`readLock=InProcess`/`Rename` on the gate URI instead of atomic
  publish**: `Rename` rewrites the path under a `.camel-lock` name and
  couples the fixture to lock semantics under test elsewhere; the atomic
  publish is one line and keeps the fixture on the stock configuration.
