# Design: route-server-timing

## Context

Two tests in `crates/camel-cli/tests/compiled_artifact_test.rs` encode the
`cli-compile` "Long-running route-server artifacts" contract
(`openspec/specs/cli-compile/spec.md:669`): first signal drains gracefully
and exits 0 (scenario :731), second signal force-exits code 1 (scenario
:741). Both flaked under machine load with the test file unmodified
(bd rc-vviig, rc-rgq6h — siblings, both p2, both name each other).

### Spec-canon check (mission deliverable 5)

`openspec/specs/` searched for route-server/shutdown requirements: the
contract lives in `cli-compile` ("Long-running route-server artifacts") and
`cli-startup` ("camel run force-exits on repeated stop signals"). **No
wall-clock number appears anywhere in the canon**: the drain requirement is
stated against "the configured drain budget" (a config knob,
`drain_timeout_ms`, camel-config root key, default 10000, documented in
`docs/src/configuration/schema.md:28`). The tests therefore do NOT encode a
normative timing contract; they encode normative BEHAVIOR with harness-local
timing. `skip_specs: true` is set; no spec delta is authored.

## Mechanism analysis

### rc-vviig — `route_server_drains_inflight_request` ("got None")

The flow (`drain_inflight_flow`, :3032): free port → 3 s delay doc →
compile/deploy → boot → GET on a thread → wait for the `slow-enter` marker
(request provably inside the delayed step) → SIGTERM → the response must
arrive as 200 + `slow-pong` → exit 0 → completed report.

`got None` means `http_get` returned `None` (:2483). `None` conflates
several failure paths — connect/write failure, the **5 s read timeout**,
or a status/body parse failure after a dropped exchange (:2483-2501) — so
WHICH cliff fired in the wild is **unproven**. Two candidate cliffs exist,
both fixed by this change: (1) the harness's fixed 5 s read timeout, whose
read window covers connect → write → server accept → dispatch → the
**3 s delay step** → response write, so machine-wide stretch (the ticket's
202.3 s full-target run vs 146.9 s clean) can push the silent-read gap
past 5 s while the server is still behaving correctly; (2) the server-side
drain budget (10 s default) — an exchange stretched past 10 s after
SIGTERM is dropped by design (probe below), which surfaces as `None` too.
The knob probe below proves budget BEHAVIOR, not the cause of the original
flake; the fix removes both cliffs and keeps the assertion meaning.

**Probe evidence (constructed, recorded 2026-12-13):** a standalone
artifact with a 15 s delay route, request in flight, SIGTERM 1 s into the
delay (~14 s remaining):

- default budget: body completes at **10.00 s** after SIGTERM, slow-pong
  **MISSING**, exit 0, report `completed` — the budget IS enforced and the
  in-flight work IS dropped at expiry (spec-conformant);
- embedded `Camel.toml` `drain_timeout_ms = 60000` (compiled with
  `--config`): body completes at **14.00 s** after SIGTERM, slow-pong
  **DELIVERED**, exit 0, report `completed` — the embedded-config knob is
  honored by the artifact runtime
  (`resolve_virtual_store` → `CamelConfig::from_toml_value_with_env` →
  `drive_lifecycle`, the same run path that reads
  `camel_config.drain_timeout_ms` at `run.rs:529/:663`).

Two corollaries recorded for honesty:

- the `completed` report does NOT prove a given exchange survived — only
  the HTTP 200 + body assertion does. All assertions stay.
- the env override (`CAMEL_DRAIN_TIMEOUT_MS`) is NOT available for
  artifacts: sealed artifacts ignore ambient env overrides
  (`from_file_sealed_ignores_ambient_env_overrides`, camel-config). The
  compile-time `--config` surface is the sanctioned lever (CONTEXT-MAP
  "Compiled artifact v1 non-goals": no compile-time `CAMEL_*` overrides;
  embedded config via `--config` is the supported surface).

### rc-rgq6h — `route_server_second_signal_force_exits` (exit 0 after pair)

The flow (:3612): wait for the earliest boot marker (`from the embedded
virtual store`, 5 ms poll) → deliver INT+TERM as ONE `sh -c` (kill
builtins, µs gap) → require exit 1 + `forcing exit` WARN.

Production mechanism (`run.rs:605-645`): signal streams are armed before
boot; the shutdown select consumes the first buffered signal; the
force-exit task polls the entry-registered streams **only across teardown**
and is aborted once shutdown completes. A second signal arriving after the
guard is aborted is recorded-but-unconsumed and the process exits 0 —
CORRECT production behavior for a precondition the spec never promises
(the scenario's GIVEN is "both buffered before the shutdown wait begins").

Under parallel load the marker observation is stale (pipe-drain lag) and
the delivery thread can be descheduled; the pair can land past the guard
window and the test then asserts an outcome the spec does not promise for
that timing. Late delivery is the CANDIDATE explanation — reproduced
harness-side under constructed load (2/19 squeezed family runs, exact
ticket signature) — not a proof that the original misses were
harness-only; a lossy guard would produce the same exit 0. The fix is
designed so that distinction no longer matters: the latch guarantees the
scenario's GIVEN, and any exit 0 under that guaranteed precondition fails
when observed. No production change (mission constraint: the probe shows
no production bug).

The sibling `run_signal_test::second_sigterm_during_teardown_force_exits`
documents the same honest-window caveat in its comments.

## Constructed repro (mission deliverable 1) — recorded BEFORE the fix

Load construction: `taskset`-constrained test tree (affinity inherited by
every artifact and compile child the tests spawn) + unpinned CPU hogs
(`sh -c 'while :; do :; done'`), the 8-test `route_server` family in one
`cargo test --test compiled_artifact_test route_server` invocation.

| run | squeeze | threads | iterations | force-exit miss (exit 0) | drain `got None` |
|-----|---------|---------|-----------|--------------------------|------------------|
| A | 4 cores + 8 hogs | 4 | 6 | **1** (iter 2, exact rc-rgq6h signature: "the buffered second signal must force-exit 1; exit 0 means the force-exit arm never fired … got 0") | 0 |
| B | 2 cores + 10 hogs | 4 | 8 | 0 | 0 |
| C | 1 core + 10 hogs | 4 | 5 | **1** (iter 2, same signature) | 0 |
| D | full 91-test target, 2 cores + 10 hogs | 12 | 2 (240.3 s, 200.3 s) | 0 | 0 |

- rc-rgq6h is REPRODUCED under constructed load: 2 misses across 19
  family-scale iterations (runs A+C, ≈10% per iteration), both with the
  exact ticket signature.
- The drain test was NOT made to fail deterministically (mission
  deliverable 1's fallback applies): 21 constructed-load iterations
  (runs A-D; 19 family-scale + 2 full-target, up to 6x oversubscription,
  run lengths comparable to the wild 202.3 s failing run) all green. A
  slowed-child probe explains why: the artifact pinned to a saturated core
  (~11% of one core, 8 hogs sharing it) still served the 3 s exchange in
  ~3 s — the route-server's CPU slices are µs-scale and starve-tolerant, so
  scheduling famine alone does not open a 5 s read-silence window. For the
  drain test, **bd rc-vviig supplies the red side** (its own recorded
  evidence: the exact `got None` signature in a 202.3 s full-sweep run with
  the test file unmodified by the change under test, vs 146.9 s clean rerun
  and 3/3 green isolated reruns); this change does not attribute the wild
  firing to any machine condition beyond what the ticket recorded.
- The drain MECHANISM is fully characterized by construction (knob probe,
  above): the only two cliffs between "request provably in flight" and
  `None` are (1) the harness's fixed 5 s read timeout and (2) the
  server's 10 s budget dropping the exchange — both removed by the fix,
  and the drop path is PROVEN to still fail the test (probe: dropped
  exchange → slow-pong MISSING → the `Ok(Some((200, body)))` guard fails).

### Executable load commands (runs A-D)

```sh
# run A: family, 4 cores / 4 threads, 8 hogs
hogs=(); for i in $(seq 1 8); do sh -c 'while :; do :; done' & hogs+=("$!"); done
taskset -c 0-3 cargo test -p camel-cli --no-default-features \
  --features flavor-regular,exec --test compiled_artifact_test \
  route_server -- --test-threads=4
kill "${hogs[@]}" 2>/dev/null
# run B: family, 2 cores / 4 threads, 10 hogs
hogs=(); for i in $(seq 1 10); do sh -c 'while :; do :; done' & hogs+=("$!"); done
taskset -c 0-1 cargo test -p camel-cli --no-default-features \
  --features flavor-regular,exec --test compiled_artifact_test \
  route_server -- --test-threads=4
kill "${hogs[@]}" 2>/dev/null
# run C: family, 1 core / 4 threads, 10 hogs
hogs=(); for i in $(seq 1 10); do sh -c 'while :; do :; done' & hogs+=("$!"); done
taskset -c 0 cargo test -p camel-cli --no-default-features \
  --features flavor-regular,exec --test compiled_artifact_test \
  route_server -- --test-threads=4
kill "${hogs[@]}" 2>/dev/null
# run D: full 91-test target, 2 cores / 12 threads, 10 hogs
hogs=(); for i in $(seq 1 10); do sh -c 'while :; do :; done' & hogs+=("$!"); done
taskset -c 0-1 cargo test -p camel-cli --no-default-features \
  --features flavor-regular,exec --test compiled_artifact_test \
  -- --test-threads=12
kill "${hogs[@]}" 2>/dev/null
```

Environment: `CARGO_TARGET_DIR=/home/shared/tmp/route-server-timing/target`,
`TMPDIR=/home/shared/tmp`, `SCCACHE_CACHE_SIZE=12G`, worktree
`/home/shared/rust-camel-worktrees/route-server-timing`. Logs recorded at
`/home/shared/tmp/route-server-timing/before-fix*.log`.

## Chosen fix

### Drain test — option (a): generous timeouts on observable events, plus the spec's own "configured drain budget"

(Amended 2026-12-15 per the e_opus evidence ruling and the consumer-timeout
ruling — numbers only: the delay/window rise from 10 s to 25 s after run-D-3
measured a 16.39 s marker→signal pipeline stretch (no concurrent cargo) that
honestly reds a 10 s window; the window is now DERIVED from the delay so it
cannot drift from what it proves, and 25 s stays 5 s under camel-http's
hard 30 s `CONSUMER_REQUEST_TIMEOUT`.)

1. **Configure the drain budget** through the sanctioned embedded-config
   surface: the drain flow compiles with `--config Camel.toml` carrying
   `drain_timeout_ms = 60000` (2.4× the 25 s delay; the server-side arbiter
   stops being tight on any realistic load stretch; the exchange must still
   be PROVABLY in flight — see the ordering proof below).
2. **The fixture proves the scenario's ordering** (spec-bless round 3
   fix, evidence-ruling amendment): the spec scenario requires SIGTERM
   **while the request is in flight** — a stale `slow-enter` marker
   observation must not permit a green idle-shutdown run (parent
   descheduled past the delay → response delivered BEFORE the signal →
   every existing assertion still passes on an idle shutdown, proving
   nothing). Two changes close the gap:
   the flow's delay rises to `slow_rest_doc(port, SLOW_DELAY_MS)` with
   `const SLOW_DELAY_MS: u64 = 25_000;` (25 s — sized to the observed
   clean-run marker→signal pipeline max of 16.39 s with 8.6 s margin, while
   staying 5 s under the consumer timeout; a 29.17 s observation from the
   same era was REJECTED as externally contaminated (mission-728 cargo ran
   concurrently) and does not size the window; the configured 60 s budget
   covers the remaining ≤ 25 s of delay), and after the response/exit/report
   assertions the flow PARSES the artifact's own captured timestamps — the
   leading RFC3339 stamp of the `slow-enter` line and of the
   `Received SIGTERM` line (same clock, same captured buffer) — and
   REQUIRES `T(SIGTERM consumed) − T(slow-enter) < ORDERING_WINDOW_MS`
   where `const ORDERING_WINDOW_MS: i64 = SLOW_DELAY_MS as i64;` — the
   window is the CONFIGURED DELAY, not a separate constant (a fixed
   constant drifts from what it proves). The response can only exist at
   `T(slow-enter) + 25 s`, so a signal consumed inside the window
   provably landed while the request was in flight; a delta ≥ delay means
   the exchange had completed before the signal, so the run is
   NON-EVIDENCE BY CONSTRUCTION, not a flake.
   Unparseable timestamps fail loudly (no skip). Budget arithmetic
   RECORDED: the signal arrives ≤ 25 s after slow-enter → ≤ 25 s of drain
   left, under the 60 s budget; the 90 s probe read timeout covers 25 s
   delay + 60 s squeeze lag (5 s spare); the child exit deadline is 90 s ≥
   drain budget 60 s + delay 25 s = 85 s. Cost ≈ +15 s per drain-test run.
3. **Parameterize the probe deadline**: `http_get` gains a read-timeout
   parameter (default stays 5 s for all other callers); the drain flow uses
   90 s — a generous TIMEOUT on the observable event "response completed",
   not a tight deadline. The `rx.recv_timeout` rises 20 s → 90 s (≥ the
   read timeout) and the exit wait 30 s → 90 s (≥ drain budget + delay),
   so no harness deadline is tighter than the server's own budget decision.
   MANDATORY 408 RIDER: when the flow observes `Some((408, _))`, the
   failure message names `CONSUMER_REQUEST_TIMEOUT` (camel-http, lib.rs
   1534, 30 s, hard, no override) as the cause —
   CONSUMER_REQUEST_TIMEOUT is a WHOLE-DISPATCH timeout (it bounds the
   entire request handling, not a single stage, and can fire after the
   delay completes but before dispatch returns), so a 408 is a
   harness-config defect, never a drain defect.
4. **Assertions unchanged**: 200 + `slow-pong` body, exit 0, exact
   `COMPLETED_ROUTE_REPORT`, plus the new ordering proof. Failure path
   intact: a dropped exchange surfaces as connection close with no/partial
   body → `None` or non-200 → the `Ok(other)` arm fails the test (probe
   corollary: the report says `completed` either way, so the body assertion
   is the load-bearing one — it stays exactly as strict as today; the M2
   probe observed the drop path returning Some((503, Service
   Unavailable)) rather than None — recorded in follow-up rc-hazhx).

### Force-exit test — test-only boot latch held until both signals are WITNESSED, no retry

The spec bless rejected both a retry (exit 0 does not prove a late pair; a
retry could mask an intermittently lossy guard) and a kernel-queueing
latch (state `T` + two successful sends proves kernel queueing, not the
two buffered stream notifications the scenario's GIVEN requires — after
`SIGCONT`, tokio's driver broadcasts each signal kind separately and the
guard could be aborted in that gap). The fix holds boot at the marker
until BOTH signals have been witnessed on test-only tokio listeners, then
releases boot — entirely in test code, no `SIGSTOP`, no retry:

1. **Child-side latch** (`run_child`, test-owned code path). When the env
   key `CAMEL_TEST_BOOT_LATCH_MARKER` is set (the second-signal flow's
   `spawn_child` passes it; no other child carries it), the child
   pre-installs a global `tracing` subscriber BEFORE the artifact runtime
   boots: `tracing_subscriber::registry().with(fmt::layer()
   .with_writer(LatchWriter).with_filter(LevelFilter::INFO))` via
   `try_init()`. The runtime's own subscriber assembly uses `try_init()`
   (`camel-config/src/context_ext.rs:1069/:1166`), which fails silently
   when a global subscriber is already set, so the pre-installed one wins.
   The layer explicitly enables **INFO and WARN** (`LevelFilter::INFO`
   covers both) and forwards every event to the real stdout — the
   `forcing exit` WARN and all boot markers the assertions grep are
   preserved.
2. **The latch fires at the marker, on the `block_on` caller.** The marker
   event is logged by the boot code running on the `block_on` caller
   thread; the latch holds THAT thread, so boot physically cannot continue.
   `LatchWriter`, on the first event whose message contains
   `from the embedded virtual store`: (a) constructs two test-only witness
   listeners on the current runtime —
   `tokio::signal::unix::signal(SignalKind::interrupt())` and
   `SignalKind::terminate()`, the identical API the production streams use
   (`run.rs:296/:304`); multiple same-kind Signals are supported and each
   listener receives its own notification — the witnesses never consume
   the production streams' notifications; (b) spawns one task per witness
   setting an `AtomicBool` on completion; (c) forwards the complete marker
   line to stdout inside a scoped block that writes and flushes and drops
   the stdout lock BEFORE any waiting; (d) then blocks the `block_on`
   caller on a bounded wait (poll the two `AtomicBool`s at 5 ms, timeout
   60 s). The runtime's pool workers drive the witnesses and the driver
   while the caller is blocked. **Fail closed**: if the marker
   write/flush fails (e.g. `BrokenPipe` — the fmt layer would swallow a
   returned `Err` and let boot continue, so the writer handles it
   itself), or the witness wait times out, the child exits immediately
   with the distinct code **3** (neither 0 nor 1; 2 is the reserved
   integrity code) plus a stderr explanation — boot never proceeds past
   the marker without both witnesses having fired.
3. **Parent-side handshake** (`second_signal_force_exit_flow`): wait for
   the marker (existing `wait_for_marker_tight` — released only after the
   witnesses are armed) → deliver the pair as ONE
   `sh -c "kill -INT {pid} && kill -TERM {pid}"` — BOTH kill statuses
   checked (`&&`); the current code checks only the second — → the child's
   witnesses fire (the process is fully running; delivery is immediate),
   the latch releases, boot continues, the shutdown select arms, both
   production permits are already set → the first is consumed, the
   force-exit guard consumes the other → exit 1 → wait for exit
   (`wait_exit_code(90 s)`) → assert exit 1.
4. **Bounded WARN capture after exit** (bless cross-reference:
   `spawn_drained` detaches its reader threads, so an immediate
   `captured()` can miss a line the child already wrote —
   `compiled_artifact_test.rs:1339-1367`): the `forcing exit` assertion
   waits bounded (5 s poll at 5 ms) for the WARN to appear in the captured
   buffers before asserting.
5. **No retry, and confirmed exit 0 routed AROUND the substring retry**:
   the bind-race retry (`with_bind_race_retry`, :2534-2541) retries any
   failure whose TEXT contains `Address already in use` — captured output
   of a failed attempt can legitimately contain that substring, which
   would smuggle a confirmed exit-0 failure through a retry. The
   confirmed-miss failure text therefore carries a dedicated mark
   (`CONFIRMED_FORCE_EXIT_MISS`) and `with_bind_race_retry` must NOT
   retry any failure containing it (bind-race retry stays for everything
   else). A confirmed-pair exit 0 fails the test on the first attempt,
   every time it is observed: the latch guarantees the scenario's GIVEN
   (both signals notified while boot is held before the shutdown wait),
   so an exit 0 under it is a real guard defect — late delivery is
   eliminated as an explanation by construction. **Not weakening**
   (mission deliverable 4).
6. **Bounded, no orphans, no hang**: on marker-write failure or witness
   timeout the child exits itself with code 3 (no stopped or serving
   orphan; the bless rejected a SIGSTOP latch precisely because
   `KillOnDrop` only runs on drop). The parent's bounded polls fail
   loudly on any miss. No unbounded wait (lint-unbounded-wait clean).

### Why not the other options

- (b) measured baseline × multiplier: machinery (baseline probing, ratio
  bookkeeping) for a value the spec itself exposes as a config parameter;
  the 60 s budget is 2.4× the flow's 25 s delay — a documented constant
  ratio with no measurement loop to maintain.
- (c) fixed budget shown never tight: fixed budgets are the defect class
  under fix — a fixed deadline against a variable machine is what both
  tickets observed; the 5 s read timeout is a CANDIDATE (unproven) cause
  of the wild drain miss, and generous timeouts on observable events are
  the fix. Rejected.
- Serializing the whole route_server family (the ticket's alternative):
  would slow every run to fix one test's race; the latch is scoped to the
  one flow that needs it.
- Retry-on-exit-0 (the first draft, rejected by the spec bless): exit 0
  does not prove a late pair — a retry could mask an intermittently lossy
  guard; the witness latch removes the race without a retry.

## Out of scope

- `route_server_drains_backpressured_client` shares the file and the
  `http_get` helper family but uses its own head-only client thread and was
  never observed failing; untouched (deliverable 3 scopes the fix to the
  two named tests).
- Production shutdown/drain code: the probe shows the budget enforced and
  the drop-at-expiry spec-conformant; no production bug found, so no
  production change (mission constraint).
- `ArtifactScratch` harness, `.opencode/*`, `.github/*`, `flake.nix`, ADRs:
  untouched.

## Post-fix validation

The 23-RUN GATE (e_opus evidence + consumer-timeout + simplify rulings;
commands in tasks.md Task 1.3 step 2, recorded to `after-fix*.log`): 3
full-target run-D + 10 family run-A + 10 family run-C runs on the AMENDED
code, ONE of our runs at a time, every run counts (no discard, no retry —
the simplify ruling forbids the contamination excuse), every run exit=0.
Across all 23 logs, grep-verified zero events: `never fired`
(exit-0-after-pair), `CONFIRMED_FORCE_EXIT_MISS`, `boot latch` (latch
fail-closed), AND the ordering-assertion failure (`must be consumed
inside`) — the requirement is not merely green final test results. With
the latch, a confirmed pair is one delivered while boot is provably held
at the marker — both child-side witness listeners fired, both `kill` sends
succeeded (`&&`); any such pair yielding exit 0 is a defect, retry or not.
Any red run blocks the mission: stop and park with the log and the
measured delta, whatever else was running. The mission gate table (order
§Gates) recorded with exit codes.
