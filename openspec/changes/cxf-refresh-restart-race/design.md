# Design: cxf-refresh-restart-race

bd: `rc-a89bk`. Probe evidence is in §Probe; the fix is pool.rs-only.
Rev 3 — incorporates spec-bless round 2 findings (atomic check-and-send via
`send_if_modified`, frozen executor contract restored by dropping the
`restart_slot` guard, Ready-only publication, transition-level tests with
injected connect outcomes) and plan-review rounds 1-3 (entry gate lives
solely in `finalize_refresh`, `RefreshConnectFailure` fields consumed by a
`warn!` log, watch borrow-clone deadlock avoidance, `+ Send` connector,
transition/no-notification assertion mechanics, `-p camel-component-cxf`
package name).

## Probe (reproduction + root cause)

### Probe log

- Local bridge: `cargo xtask build-cxf-bridge` with Docker GraalVM CE →
  `bridges/cxf/build/native/cxf-bridge` — SUCCESS (96.3 MB,
  sha256 `83ec08e96f2886bb85d413c5ce0b88203ceac4cc4bb1b1d6dc4f9fbb2b600716`).
- Reproduction: `cargo test -p camel-test --features integration-tests
  --test cxf_test listener::cxf_consumer_mutual_tls_restart_preserves_ca_and_port`
  with `CAMEL_CXF_BRIDGE_BINARY_PATH` pointing at the local binary; observed
  outcomes (pass/fail per iteration, listener pid/state log lines) are
  recorded in the park report as OBSERVED evidence, kept separate from the
  CI log ordering below, which is INFERRED from the bd issue's quoted log.

### Code walk (b9d431851)

Relevant senders of demoting states (`Degraded`/`Restarting`) in
`crates/components/camel-cxf/src/pool.rs`:

1. Health monitor (`spawn_health_monitor`, pool.rs:563-768): owns recovery.
   Its `Restarting` branch takes `slot.process.lock()`, `take()`s the old
   process, stops it, starts a new one (start/connect/health WITHOUT the
   lock), then re-takes the lock to store the fresh process and only after
   releasing it sends `BridgeState::Ready`. Its health-tick failure path
   sends `Degraded` WITHOUT holding the process lock, and its
   `Degraded`-branch sends `Restarting` lock-free too. Watch-state writes
   are NOT serialized by the process lock — only the process take/store is.
2. `restart_slot` (pool.rs:770-777): unconditional
   `state_tx.send(Restarting { attempt: 0, next_at: now })` — no state check.
3. `refresh_slot_channel` (pool.rs:779-799): takes the process lock, connects
   on the process under the lock; on connect failure returns
   `Err(CxfError::Transport)`; on `None` (process taken → restart in flight)
   silently returns `Ok`. On success it unconditionally sends
   `Ready { channel }` — it can overwrite monitor-owned states.

Callers (all escalation sites): consumer.rs:395-397 and 536-540
(`refresh_slot_channel` err → `restart_slot`), producer.rs:57-84
(`recovery_request`: refresh err → `RecoveryRequest::RestartSlot` →
`restart_slot`).

### Root cause (exact interleaving)

A dead bridge process does NOT change slot state — the slot stays
`Ready { channel }` (stale) until the monitor's next health tick fails. Both
the consumer and the monitor therefore detect the death independently:

1. Test SIGKILLs the bridge pid. State: `Ready{stale}`.
2. Consumer open attempts fail `Unavailable` twice → threshold →
   `refresh_slot_channel`: lock holds `Some(dead process)`, `connect()` fails
   (CI log: 58.612 → 59.623, ~1 s inside connect) → returns `Err` →
   `restart_slot` sends `Restarting{attempt:0}`.
3. Independently, the monitor's health tick (interval 500 ms in the test pool,
   5 s default) fails on the dead process → `Degraded` → its next loop
   iteration → `Restarting{attempt:0}` → restart: stops the (dead) old
   process, starts a fresh one, stores it, sends `Ready`. The test's
   `wait_until` (pid changed) and `wait_mutual_get_ready` (GET 200) observe
   this fresh bridge.
4. If the consumer's step-2 `Restarting` send lands AFTER the monitor's step-3
   `Ready` send (plausible: monitor detection + start ≈ consumer's connect
   timeout), the monitor's next loop iteration sees `Restarting{attempt:0}`
   and **restarts again — stopping the healthy fresh bridge**. The test's
   POST then hits the restart window: the listener has no attached consumer
   stream / slot not Ready → 503 → assert at listener.rs:1053 fails.

`b5f5d8453` did not create the race; it changed the arrival time of the
consumer's restart request (typed classifier advances the failure counter
exactly on the two `Unavailable` opens instead of the old text heuristic),
which moved the consumer's `restart_slot` into the fatal window. The
classifier itself is correct and stays frozen.

Secondary hazards (same fix covers them): `restart_slot` resets the monitor's
backoff (`attempt: 0`) whenever it fires mid-restart; the producer's
`RecoveryRequest::RestartSlot` escalation has the identical stale-generation
hazard; `refresh_slot_channel`'s unconditional `Ready` send on connect success
can overwrite monitor-owned states.

## Decision: state-first authorization under the process lock, no caller escalation

### Why caller escalation cannot be saved

Checking `Ready` before `restart_slot`'s send does not fix the race: the
stale state in the fatal scenario IS `Ready` (process death never updates
state), so the guard passes and the second restart still fires. Worse, a
state-only guard cannot distinguish a stale-Ready dead process from a
fresh-Ready replacement, and the caller escalation (`refresh` err →
`restart_slot`) can be delayed by scheduling until after the monitor
completed — at which point a guarded escalation still sees a fresh `Ready`
and demotes the replacement. The escalation itself is the defect; the fix
removes it: `refresh_slot_channel` reports success on every recovery-handled
path, so callers never escalate a stale generation. `restart_slot` keeps its
frozen executor semantics (unconditional observable `Restarting` transition,
as canon requires) and becomes unreachable from the transport-failure path.

### New `refresh_slot_channel` (decision + atomic send under the process lock)

The process lock pins WHICH process is tested; it does not serialize watch
sends. Both the check and the send are therefore made atomic with respect to
ALL state senders using `watch::Sender::send_if_modified` (its closure runs
under the watch channel's internal lock, so a plain `send` from the monitor
cannot interleave between the check and the write):

```
lock slot.process (held across the WHOLE decision, as today)
1. ENTRY GATE — inside finalize_refresh, the single gate authority:
   state = state_rx.borrow().clone()     // clone, never hold the borrow guard
                                         // across the await: tokio watch shares
                                         // one internal lock between borrow() and
                                         // send_if_modified — a held read guard
                                         // deadlocks the task's own write
   Restarting | Degraded | Starting | Stopped -> Ok(())   // monitor owns recovery
                                                          // (connect not attempted)
   Ready                                      -> continue
2. wrapper, derivation precondition only:
   process = guard.as_ref(), None -> Ok(())              // monitor holds the process;
                                                         // monitor owns the next transition
3. connect() against the process stored under this lock:
   Ok(channel) -> send_if_modified: only when the CURRENT state is Ready,
                  write Ready{channel}                     // Ready-only publication
                  Ok(())
   Err(e)      -> warn!(message, endpoint)                  // consumes the carrier
               -> send_if_modified: only when the CURRENT state is Ready,
                  write Restarting{attempt:0, now}         // one demotion, pool-issued
                  Ok(())                                   // recovery handled — no escalation
slot missing -> Err(unchanged)
```

The failure carrier is `RefreshConnectFailure { message, endpoint }`; the
connect step is injected as a lazy connector (production derives it from the
process under the lock, tests script outcomes over real lazy channels).

Delegation on entry (step 1) means monitor-owned slots never even attempt a
connect — including `Starting`, which no production path ever leaves for a
refresh to re-enter (the process is stored only together with the initial
`Ready` send), and `Stopped` under shutdown.

### Authorization rule (what may demote)

A demotion is issued ONLY by the conjunction of:

- slot state claims `Ready` at decision time AND still claims `Ready` inside
  the atomic `send_if_modified` check (no separate re-read — the check and
  the write are one atomic operation), and
- the `connect()` failure was observed against the process stored under the
  process lock IN THIS CALL.

The connect is itself the current-generation failure test. Old-generation
evidence (the failures that triggered the refresh) never demotes a
replacement: a refresh that acquires the lock after the monitor's store
cannot test the old process — the lock yields the replacement, whose connect
succeeds and takes the publication path. `Ready` is not treated as "stale";
it is only the precondition under which a fresh, current-generation connect
failure may demote. Symmetrically, a NEW failed connect against the
replacement (if the replacement itself dies) legally demotes — that is a new
generation.

### Race proof

- **A demotion can never land on a completed restart.** The monitor
  publishes `Ready` only after storing the fresh process, and the store
  requires the process lock. The demotion decision + atomic send happen
  while the caller holds that same lock: if the caller observes
  `Some(dead old)` under the lock, the monitor is necessarily blocked before
  its take — it has NOT completed a restart, so the caller's `Restarting` is
  the first-restart trigger for that generation, never a second one. A
  refresh that acquires the lock only AFTER the monitor's store finds the
  replacement and succeeds — no demotion, no escalation.
- **No erase / redundant-demotion interleavings.** The monitor's `Degraded`
  (health-tick failure) and `Degraded`-branch `Restarting` sends are
  lock-free and may land while the caller holds the process lock — before,
  during, or after its connect. Every caller write is a single atomic
  `send_if_modified` gated on `Ready`: if the monitor published
  `Degraded`/`Restarting` in the meantime, the gate fails and nothing is
  written (no successful-refresh erase, no redundant demotion, no attempt
  reset). In the residual window where the caller's atomic demotion and the
  monitor's own `Restarting{0}` target the same dead generation, both are
  the SAME first-restart request — the monitor consumes one `Restarting` and
  restarts once.
- **No delayed caller escalation exists.** `refresh_slot_channel` returns
  `Ok` on every recovery-handled path, including the self-issued demotion.
  The `Err`-branch callers (`restart_slot` escalation) are unreachable for
  dead processes, so a demotion can never arrive after a completed restart
  via scheduling delay.

### Caller behavior (unchanged code, new outcomes)

- Consumer: `TriggerRefresh` → `refresh_slot_channel` → `Ok` in all
  recovery-handled cases → the `restart_slot` branch is not taken → the loop
  sleeps its reconnect delay and re-enters `await_ready_channel`, awaiting
  the new `Ready` (bounded by the existing reconnect policy + cancellation).
  Threshold, counter reset, typed classification, metrics, log levels
  unchanged.
- Producer: `recovery_request(true, Some(Ok(()))) = None` — no escalation on
  delegated/demoted refreshes; the typed transport error shape is unchanged
  (`transport_failure_error` with `refresh_failure = None`).

### Producer-contract reconciliation (frozen `cxf-producer-transport`)

The frozen requirement "Recovery requests are zero, one, or
restart-only-on-refresh-failure" governs the caller-side pure mapping
(`recovery_request`) and its executor. Nothing in this change edits
`recovery_request` or `apply_recovery`, and `restart_slot` keeps its frozen
executor behavior — an unconditional observable `Restarting` transition —
so the canon sentence holds verbatim for any restart request still applied.
What changes is pool-internal: the pool stops REPORTING failure for
monitor-owned dead processes (recovery is handled, not failed), so the
escalation simply is not triggered. `restart_slot` becomes unreachable from
the transport-failure path; its unconditional semantics are preserved (and
unit-proven) rather than guarded. The new pool-side rule is specified in the
delta capability `cxf-slot-recovery-ownership`. No owner ruling required: no
frozen scenario is contradicted.

### Residual harness finding (OBSERVED in the local repro)

`repro-before-1.log` (BEFORE, with the real bridge) failed at
listener.rs:1053 with 503 — but the log shows exactly ONE restart
(08:42:54.175 → `restarted successfully` 08:42:55.211) and NO
`CXF consumer stream opened successfully` line between that restart and the
panic: this iteration hit the BENIGN interleaving (the consumer's
`restart_slot` send at 08:42:55.028 landed while the monitor was inside its
restart and was absorbed), yet the test still failed — because the bridge's
SOAP publisher answers GET 200 WITHOUT checking the consumer stream
(`SoapEndpointPublisher.java:272-275`) while POST checks stream availability
first and answers 503 pre-stream (`:601-610`). The consumer's reconnect
backoff leaves a window after the replacement is Ready where GET 200 but no
stream is attached → the test's immediate POST gets 503. Both mechanisms —
the product double-restart race (fatal interleaving, inferred for CI from
bd) and this harness ordering bug (OBSERVED locally) — funnel into the same
assertion failure. The pool fix removes the product race; the harness needs
a bounded readiness probe.

Probe candidates:

- `pool.consumer_profile_active_for_test` — REJECTED with evidence: the
  profile guard is registered once in `Consumer::start` (consumer.rs:262)
  and lives for the consumer task's lifetime; it does NOT track stream
  (re)attachment after a bridge restart.
- Garbage-body POST probe — CHOSEN with positive proof: POST an invalid
  body to the listener with the mutual-TLS client. A DETACHED stream hits
  the pre-stream availability gate: HTTP 503 + Retry-After + plaintext,
  never a SOAP fault (`SoapEndpointPublisher.java:603-606`). An ATTACHED
  stream lets the Java bridge reject the bodyless POST after the gate and
  before Rust dispatch with the Sender fault
  `request envelope has no SOAP Body` (MissingSoapBodyException,
  `SoapEndpointPublisher.java:634`; fault-matrix status 500) — the route is
  never reached. The probe therefore requires the POSITIVE pair
  (HTTP 500 AND body containing `no SOAP Body`), not a bare `!= 503`
  (which could accept unrelated 404s). Bounded (`wait_until`, 30 s,
  250 ms). The authenticated POST stays single-shot with all assertions
  preserved. (A rejected candidate: gating on the Rust-side
  `build_exchange` rejection — the invalid body never reaches Rust.)

## Alternatives considered

- **State check inside `restart_slot` (guard)**: does not fix the race (the
  stale state IS `Ready`), cannot authorize delayed escalation against a
  fresh `Ready`, and would contradict the frozen executor canon for
  non-`Ready` slots. Rejected (spec-bless rounds 1-2).
- **Keep `Err` after the self-issued demotion** so callers still escalate:
  re-opens a deterministic window (caller descheduled between refresh's
  `Err` and its `restart_slot` while the monitor completes). Rejected.
- **Separate re-read + send instead of `send_if_modified`**: two steps are
  not atomic against the monitor's lock-free sends — a successful refresh
  could erase a just-published `Degraded`, or a failed refresh could issue a
  redundant demotion. Rejected (spec-bless round 2, finding 1).
- **Generational restart tokens / epoch counter on `BridgeSlot`**: larger
  surface (new field, new send protocol) for a race the process lock plus
  atomic watch send already close. Rejected (complexity).
- **Remove consumer-initiated recovery entirely** (always delegate to the
  monitor): would slow recovery by up to one health interval (5 s default)
  for the stale-Ready case. Rejected; the pool-issued demotion keeps the
  fast path.
- **Fabricate `BridgeProcess` for unit tests**: fields are private and the
  only constructor spawns a real bridge binary; adding a test constructor
  would touch `camel-bridge` (out of mission scope). Rejected — see tests.
- **Fix only the test** (poll POST until 200): hides the product defect.
  Rejected; harness change only if reproduction proves a residual GET-ready
  vs stream-attach ordering bug, with product assertions kept.

## Tests (transition-level, injected connect outcomes; no bridge needed)

`BridgeProcess` cannot be fabricated (private fields; `start()` spawns a
real binary), so the refresh decision is factored into a crate-private
`finalize_refresh` helper that receives the connect step as an injected
lazy connector — the production wrapper derives that connector from the
process under the process lock, tests inject outcomes over real lazy tonic
Channels (the same seam `new_ready_for_test` already uses):

```rust
// production wrapper (holds the process lock, derives the lazy connector
// from the process, and hands both to the helper — the ENTRY GATE lives in
// finalize_refresh, exercised by T1/T2):
async fn refresh_slot_channel(&self, key: &str) -> Result<(), CxfError> {
    /* slot lookup, lock, connector derivation */
    ... self.finalize_refresh(&slot, connector).await
}
// connector: a lazy `impl Future<Output = Result<Channel, RefreshConnectFailure>> + Send`
// where the failure carries the already-formatted message + endpoint; tests
// supply futures over an invocation counter and a scripted outcome.
```

Every test asserts the WATCH TRANSITION and (where applicable) connector
invocation — not just a decision enum:

- T1 `refresh_delegates_when_monitor_owns_restart`: state
  `Restarting{attempt: 7}`, connector PRESENT (fails the test if invoked) →
  returns `Ok`, connector NOT invoked, state still `Restarting{7}` (no
  notification, no attempt reset).
- T2 `refresh_delegates_when_degraded_or_stopped_or_starting`: each of
  `Degraded`, `Stopped`, `Starting`, connector PRESENT (fails if invoked) →
  `Ok`, connector not invoked, state unchanged.
- T3 `refresh_on_ready_without_connector_returns_ok`: `Ready`, no connector
  derivable (process `None`) → `Ok`, no transition.
- T4 `ready_plus_connect_failure_demotes_exactly_once`: `Ready` + injected
  connect `Err` → returns `Ok`, state becomes `Restarting{attempt:0}`
  (exactly one demotion), no caller escalation.
- T5 `delayed_stale_recovery_against_live_replacement` (deterministic race
  assertion, delta scenario 3): `Ready{fresh}` + injected connect `Ok(lazy
  channel)` representing the live replacement → `Ok`, connector RAN (the
  replacement's connector is the one used), publication write fired
  (`has_changed() == Ok(true)`), state `Ready{new channel}` published/kept,
  NO `Restarting` transition; sub-case (b): a NEW failed connect against the
  replacement (new dead generation) legally demotes → `Restarting{attempt:0}`.
- T6 `monitor_wins_during_connect_suppresses_writes` (both outcomes): start
  `Ready`; the injected connector publishes `Degraded` on the slot INSIDE
  the connect (before returning) — then returns `Ok` → `Ok`, state stays
  `Degraded` (no publication overwrite); returns `Err` → `Ok`, state stays
  `Degraded` (no demotion). Both variants assert the connector RAN and
  refresh sent no further notification.
- T7 `restart_slot_from_ready_demotes_once` (frozen executor semantics,
  unchanged API): `Ready` → `restart_slot` → `Restarting{0}`.

e2e (real bridge, `cxf_test`): the failing
`cxf_consumer_mutual_tls_restart_preserves_ca_and_port` stays the regression
proof (SIGKILL owned pid → health-monitor restart → fresh pid + fresh
announced port → GET 200 → POST 200 + CA/client-auth assertions), with its
assertions unchanged. It is END-TO-END smoke/regression coverage, NOT the
race-stager; the deterministic delayed-refresh-vs-replacement assertion is
unit test T5. Record iteration counts: run the single test repeatedly
(bounded loop) and the full `cxf_test` suite once — baseline 61 passed /
1 failed.

Evidence discipline: park report separates OBSERVED local evidence (bridge
sha, per-iteration outcomes, listener pid/state lines) from the INFERRED CI
ordering quoted from bd.

## Spec impact

New capability delta `cxf-slot-recovery-ownership` (ADDED, one requirement,
three scenarios): single-owner recovery; delegation (Ok, no send, no
connect attempt) for monitor-owned states including `Starting`; atomic
check-and-send (`send_if_modified` semantics) for every caller write while
holding the process lock; pool-issued demotion only for a Ready slot whose
CURRENT-generation connect failed under the lock (old-generation evidence
never demotes a replacement; a new failed connect against a replacement
legally does); success reported on every recovery-handled path so callers
never escalate; Ready-only publication. `restart_slot` is unchanged and
out of the delta (frozen executor canon governs it).

## Phases

Single phase. Files: `crates/components/camel-cxf/src/pool.rs` (fix + unit
tests), `crates/camel-test/tests/cxf_test/listener.rs` (ONE bounded
pre-stream readiness probe — harness bug PROVEN by the local repro evidence
above, all assertions preserved), and
`openspec/changes/cxf-refresh-restart-race/*` (artifacts).
