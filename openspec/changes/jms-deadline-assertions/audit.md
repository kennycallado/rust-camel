# Audit: crate-wide wall-clock duration bounds in `camel-component-jms`

Task 1.2 of `jms-deadline-assertions`. Analysis only: no source, test,
manifest, or config file is changed by this audit.

- Crate: `crates/components/camel-jms` (package `camel-component-jms`).
- Enumeration surface: every `src/*.rs` and `tests/*.rs` in the crate.
- Class rule: `design.md` § "Class rule (numeric, so the audit is verifiable)".
- Line numbers: the BOUND EXPRESSION line (the line carrying the
  `Duration::…` comparison operand), never the `assert!(` opener.

## Method

```console
$ cd crates/components/camel-jms
$ rg -n "elapsed\(\)|Instant::now|SystemTime" .
$ rg -n "assert!|assert_eq!|assert_ne!" -A 3 . | rg "Duration::"
```

The primary enumeration produced **23 hits** (listed verbatim in §
"Enumeration output"). The duration-comparison supplement produced **27
lines** resolving to 25 additional bound sites (the other 2 are the same site
as a primary hit: `consumer.rs:3665`, `component.rs:5431`). The union is
**48 distinct sites**, and every one has a row in the tables below: **4
relax**, **9 keep**, **35 out-of-class**.

Class rule as applied (numeric):

- A lower bound is **IN CLASS** when its margin to the earliest plausible
  measurement
  (`nominal − timer-floor undershoot`, undershoot class ≈ 0.7–1 ms typical and
  3.753 ms deepest observed, mission 695 `46.246955 ms` at a 50 ms deadline,
  plus `49.29969 ms` mission 654) is `< 5 ms`. In-class bounds relax to
  `nominal − 10 ms`.
- A bound whose margin is `>= 5 ms` is **KEPT**, and the margin is shown.
- Upper bounds and poll-with-deadline loops are kept unless their margin is
  also `< 5 ms`.
- Non-assertion durations (configured timeouts, `tokio::time::timeout`
  wrappers, pacing sleeps, production `Instant` bookkeeping, fixture
  construction) are **out-of-class** with a one-line reason.

The deepest observed undershoot (3.753 ms) is the arithmetic worst case used
for every earliest-plausible-measurement figure below.

### Line-drift verification of the four mandated sites

All four line numbers in `tasks.md` / `design.md` match the code as read on
this worktree at audit time (pre-fix tree); **no drift** at that revision.
The relax commit inserted comments above each bound, so at the post-fix HEAD
the bound expressions live at `component.rs:5496`, `component.rs:5561`,
`component.rs:5631`, and `consumer.rs:6149` — the post-fix sites are
tabulated in `evidence/after-fix.md`:

| Mandated | Observed | Observed bound text |
| --- | --- | --- |
| `component.rs:5484` | 5484 | `elapsed >= Duration::from_millis(50)` (assert opens 5483) |
| `component.rs:5545` | 5545 | `elapsed >= Duration::from_millis(20) * 3` |
| `component.rs:5611` | 5611 | `elapsed >= Duration::from_millis(20) * 3` |
| `consumer.rs:6147` | 6147 | `elapsed >= Duration::from_secs(2)` |

Test names/locations also match: `t3_monitor_times_out_after_configured_timeout`
(`component.rs:5446`), `t6_real_monitor_three_stale_periods_zero_restarts_and_stable_child`
(`component.rs:5520`), `t6_real_monitor_verified_down_false_false_zero_restarts`
(`component.rs:5586`),
`slow_progressing_connector_has_fixed_budget_and_never_restarts_live_bridge`
(`consumer.rs:6072`).

## In-class lower bounds — decision: relax

Earliest plausible measurement = nominal − 3.753 ms. Margin = bound − earliest
plausible measurement. All four margins are 3.753 ms `< 5 ms` (margin 0
against a 0.7–1 ms typical undershoot, which is why the plan records it as
margin 0), so all four relax.

| file:line (bound expr) | Bound text | Nominal wait | Earliest plausible measurement | Margin | Decision | Reason |
| --- | --- | --- | --- | --- | --- | --- |
| `src/component.rs:5484` | `elapsed >= Duration::from_millis(50)` | 50 ms configured `health_timeout_ms` | 46.247 ms (50 − 3.753) | 3.753 ms | **relax → 40 ms** | The observed reproduction: 46.246955 ms quiet-machine floor (mission 695), 49.29969 ms (mission 654). Bound sits inside the timer floor; measured span is probe wait + replacement install, so a zero-wait probe or a deadline shaved below 40 ms still fails. 10 ms slack = 2.7× the deepest observed undershoot. |
| `src/component.rs:5545` | `elapsed >= Duration::from_millis(20) * 3` | 60 ms (three 20 ms periods) | 56.247 ms (60 − 3.753) | 3.753 ms | **relax → 50 ms** (`20 ms * 3 − 10 ms`) | Three tokio 20 ms timer periods accumulate the same granularity/wake-lag undershoot; still fails any schedule that fires the three probes without waiting the periods. |
| `src/component.rs:5611` | `elapsed >= Duration::from_millis(20) * 3` | 60 ms (three 20 ms periods) | 56.247 ms (60 − 3.753) | 3.753 ms | **relax → 50 ms** (`20 ms * 3 − 10 ms`) | Identical mechanism to 5545 (same four-probe collect over three periods); identical treatment. |
| `src/consumer.rs:6147` | `elapsed >= Duration::from_secs(2)` | 2 s production deadline | 1996.247 ms (2000 − 3.753) | 3.753 ms | **relax → 1990 ms** | Lower bound sits on the production deadline boundary of a tokio `timeout`; the same timer-floor undershoot class applies. 1990 ms still proves the deadline was not shortened by more than 10 ms. |

Post-relax slack below the earliest plausible measurement is 6.247 ms
(10 ms − 3.753 ms) for all four bounds.

## Kept bounds (margin ≥ 5 ms shown)

| file:line (bound expr) | Bound text | Nominal wait | Earliest plausible measurement | Margin | Decision | Reason |
| --- | --- | --- | --- | --- | --- | --- |
| `src/component.rs:5431` | `entered.elapsed() < Duration::from_secs(1)` | ~0 ms (gated reply released immediately after entry) | ~0 ms | **≈1000 ms** | keep | Upper bound on the prompt-success path (`t3_monitor_accepts_response_before_configured_timeout`); huge margin, no timer-floor exposure. |
| `src/component.rs:5488` | `elapsed < Duration::from_secs(1)` | 50 ms (same t3 timeout test) | 50 ms (deadline fire) | **950 ms** | keep | Upper bound: "no hardcoded three-second deadline". Margin ≫ 5 ms. |
| `src/component.rs:5549` | `elapsed < Duration::from_secs(5)` | 60 ms (three 20 ms periods) | 60 ms | **4940 ms** | keep | Upper bound on the four-probe collect; multi-second window. |
| `src/consumer.rs:1812` | `elapsed < Duration::from_secs(1)` | ~0 ms (missing bridge fails immediately) | ~0 ms | **≈1000 ms** | keep | Upper bound on the immediate "JMS bridge not available" failure; no deadline involved. |
| `src/consumer.rs:3665` | `started.elapsed() < Duration::from_secs(5)` | 100 ms configured `health_timeout_ms` (`consumer.rs:3619`, `durable_gate_bounded_health_wait`) | 100 ms (health timeout fires) | **4900 ms** | keep | Upper bound on a configured 100 ms attach gate under an outer 5 s timeout; two orders of magnitude of slack. |
| `src/consumer.rs:6151` | `elapsed <= Duration::from_secs(3)` | 2 s production deadline | 2000 ms | **1000 ms** | keep | Upper bound: one recovery operation stays bounded at the deadline + 1 s margin; the outer timeout is 3 s. |
| `src/component.rs:3861` | `if start.elapsed() >= deadline` | 2 s deadline passed at `component.rs:3870` | ~0 ms (monitor exits right after pool drop) | **≈1995 ms** | keep | Poll-with-deadline loop in `wait_monitor_exit`: `true` returns as soon as the monitor exits; it returns `false` only if the exit never lands within 2 s (5 ms poll cadence). Fails on a real hang, not on timer granularity. |
| `src/component.rs:3870` | `wait_monitor_exit(&monitor_exited, std::time::Duration::from_secs(2)).await` | 2 s deadline argument | ~0 ms | **≈2000 ms** | keep | The 2 s bound lives at this call site (the comparison is 3861); same poll-with-deadline loop, same margin. |
| `src/bridge_client_test.rs:1380` | `let deadline = tokio::time::Instant::now() + Duration::from_secs(3);` | 3 s bounded wait, notification-driven | ~0 ms (first `refresh_observed` notification) | **≈3000 ms** | keep | `next_refresh_attempt` bounded waiter: notification-driven, no sleep/poll latency; panics only if the attempt never lands within 3 s. |

Every keep margin above is ≥ 5 ms; the smallest is 950 ms.

## Out-of-class sites (one line each)

"Out-of-class" here means: not a test assertion on a measured wall-clock
duration, so the class rule does not apply.

| file:line (hit) | Text / role | Decision | Reason |
| --- | --- | --- | --- |
| `src/bridge_client_test.rs:1385` | `deadline.saturating_duration_since(tokio::time::Instant::now())` | out-of-class | Remaining-time recompute inside the 1380 helper; no separate bound. |
| `src/consumer.rs:1800` | `let start = std::time::Instant::now();` | out-of-class | Measurement start feeding 1812; not a bound. |
| `src/consumer.rs:1802` | `let elapsed = start.elapsed();` | out-of-class | Derivation feeding 1812; not a bound. |
| `src/consumer.rs:3647` | `let started = std::time::Instant::now();` | out-of-class | Measurement start feeding 3665. |
| `src/consumer.rs:6137` | `let start = std::time::Instant::now();` | out-of-class | Measurement start feeding 6147/6151. |
| `src/consumer.rs:6144` | `let elapsed = start.elapsed();` | out-of-class | Derivation feeding 6147/6151. |
| `src/consumer.rs:4374` | `tokio::time::timeout(Duration::from_secs(5), handle)` | out-of-class | `timeout` wrapper bounding a join; a bound on failure latency, not a measured wait. |
| `src/consumer.rs:4413` | `tokio::time::timeout(Duration::from_secs(5), handle)` | out-of-class | Same timeout-wrapper category (rejected-completion stream drop). |
| `src/consumer.rs:4526` | `tokio::time::timeout(Duration::from_secs(5), handle)` | out-of-class | Same timeout-wrapper category (context cancellation). |
| `src/consumer.rs:5806` | `tokio::time::timeout(Duration::from_millis(500), bridge.next_health())` | out-of-class | Timeout wrapper on a notification; no elapsed assertion. |
| `src/consumer.rs:5822` | `tokio::time::timeout(Duration::from_secs(5), handle)` | out-of-class | Timeout wrapper bounding consumer cancellation. |
| `src/consumer.rs:5876` | `tokio::time::timeout(Duration::from_millis(500), bridge.next_health())` | out-of-class | Timeout wrapper on a notification. |
| `src/consumer.rs:5899` | `tokio::time::timeout(Duration::from_millis(500), bridge.next_health())` | out-of-class | Timeout wrapper on a notification. |
| `src/consumer.rs:5909` | `tokio::time::timeout(Duration::from_secs(5), handle)` | out-of-class | Timeout wrapper bounding consumer cancellation. |
| `src/consumer.rs:5955` | `tokio::time::timeout(Duration::from_millis(500), fx.next_probe())` | out-of-class | Timeout wrapper on a probe notification. |
| `src/consumer.rs:6053` | `tokio::time::timeout(Duration::from_millis(300), fx.next_probe())` (asserts `is_err`) | out-of-class | Negative timeout wrapper: proves no probe is requested; no elapsed measurement. |
| `src/consumer.rs:6172` | `tokio::time::timeout(Duration::from_millis(500), fx.next_probe())` | out-of-class | Timeout wrapper on the post-timeout wake. |
| `src/component.rs:3778` | `tokio::time::timeout(Duration::from_secs(2), server_task)` | out-of-class | Timeout wrapper on task join/teardown. |
| `src/component.rs:6126` | `tokio::time::timeout(Duration::from_millis(500), fx.next_probe())` | out-of-class | Timeout wrapper on a probe notification. |
| `src/component.rs:6205` | `tokio::time::timeout(Duration::from_millis(200), fx.next_probe())` (asserts `is_err`) | out-of-class | Negative timeout wrapper: terminal slot must not be resurrected. |
| `src/config.rs:2530` | `assert_eq!(policy.initial_delay, Duration::from_secs(5))` | out-of-class | Field-value equality pin, not a wall-clock measurement. |
| `src/config.rs:2532` | `assert_eq!(policy.max_delay, Duration::from_secs(30))` | out-of-class | Field-value equality pin, not a wall-clock measurement. |
| `src/component.rs:1405` | `next_at: Instant::now()` (production `Restarting` publication) | out-of-class | Production `Instant` bookkeeping. |
| `src/component.rs:1429` | `let now = Instant::now();` (production restart backoff) | out-of-class | Production `Instant` bookkeeping. |
| `src/component.rs:1555` | `let next = Instant::now() + Duration::from_secs(delay_secs);` | out-of-class | Production exponential-backoff schedule. |
| `src/component.rs:4147` | `next_at: Instant::now()` inside `BridgeState::Restarting { … }` | out-of-class | Test fixture state construction, not a wall-clock measurement. |
| `src/component.rs:3859` | `let start = std::time::Instant::now();` (`wait_monitor_exit`) | out-of-class | Measurement start for the 3861 poll-with-deadline loop. |
| `src/component.rs:5422` | `let entered = Instant::now();` | out-of-class | Measurement start feeding 5431/5433. |
| `src/component.rs:5433` | `entered.elapsed()` (assertion message argument) | out-of-class | Diagnostic formatting of the same measurement as 5431; no separate bound. |
| `src/component.rs:5469` | `let entered = Instant::now();` | out-of-class | Measurement start feeding 5484/5488. |
| `src/component.rs:5482` | `let elapsed = entered.elapsed();` | out-of-class | Derivation feeding 5484/5488. |
| `src/component.rs:5539` | `let start = Instant::now();` | out-of-class | Measurement start feeding 5545/5549. |
| `src/component.rs:5543` | `let elapsed = start.elapsed();` | out-of-class | Derivation feeding 5545/5549. |
| `src/component.rs:5605` | `let start = Instant::now();` | out-of-class | Measurement start feeding 5611. |
| `src/component.rs:5609` | `let elapsed = start.elapsed();` | out-of-class | Derivation feeding 5611. |

Additional out-of-class classes present in the crate, deliberately not
table rows because they are neither `elapsed()/Instant::now/SystemTime` hits
nor duration operands of assert macros (they cannot be wall-clock bounds):

- `allow-test-sleep`-marked pacing sleeps, e.g. `component.rs:3374`,
  `component.rs:3821`; the 5 ms poll sleep at `component.rs:3864` inside the
  bounded `wait_monitor_exit` loop.
- Subprocess stub scripts that end in `exec sleep 30` (bridge stub
  lifetime), e.g. `bridge_client_test.rs:1408`, `consumer.rs:2782`,
  `component.rs:4212`, `4331`, `4491`, `4556`, `4736`, `4984`, `6232`.
- Configured timeouts and production `tokio::time::timeout` call sites with no
  assertion on the measured value (e.g. `consumer.rs:5806` family — the
  asserted ones are already table rows).

## `src/health.rs` — outcome assertions, not wall-clock bounds

`health.rs` contains **zero** hits for the primary pattern; its timeout tests
assert classification (`Healthy` / `Degraded` / `Unhealthy`, or
`CheckStatus`), never an `elapsed` bound:

```console
$ rg -n "elapsed\(\)|Instant::now|SystemTime" crates/components/camel-jms/src/health.rs
$ echo $?
1
```

(No output, exit 1 = no match.) The timeout parameter at
`health.rs:741/755/769/788/810/1419` and the `Hang(Duration::from_millis(200))`
step at `health.rs:1472` are configured probe deadlines; the assertions at
`health.rs:745-746`, `759-761`, `774-775`, `792-793`, `1422` and the
`is_err`/status checks in the hang cases compare status classifications only.
The only `sleep` in that file (`health.rs:825`) is a sleeping mock probe, not a
test pacing sleep and not a bound.

## Other files with no hits

- `src/health.rs`: zero hits (see above).
- `src/bridge_client_test.rs`: 2 hits (1380, 1385) — both table rows.
- `src/component.rs`: 15 primary hits + 9 supplement-only bound sites — all
  table rows.
- `src/consumer.rs`: 6 primary hits (1800, 1802, 3647, 3665, 6137, 6144) + 14
  supplement-only bound sites (incl. 6147/6151) — all table rows.
- `src/config.rs`: 0 primary hits; 2 supplement hits (2530, 2532) — value
  equality, table rows.
- `src/bundle.rs`, `src/headers.rs`, `src/producer.rs`, `src/diagnostics.rs`,
  `src/metadata.rs`, `src/trace_context.rs`, `src/lib.rs`: zero hits for
  `elapsed()/Instant::now/SystemTime` and zero duration operands in assert
  macros.
- `tests/jms_pool_health_schema.rs`,
  `tests/send_and_wait_b_bridged_regression.rs`: zero hits
  (`rg -c "elapsed\(\)|Instant::now|SystemTime" tests/*.rs` → no output,
  exit 1), and no duration operands in assert macros.

## Enumeration output (verbatim, `rg -n "elapsed\(\)|Instant::now|SystemTime" .`)

```text
./src/bridge_client_test.rs:1380:    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
./src/bridge_client_test.rs:1385:        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
./src/consumer.rs:1800:        let start = std::time::Instant::now();
./src/consumer.rs:1802:        let elapsed = start.elapsed();
./src/consumer.rs:3647:        let started = std::time::Instant::now();
./src/consumer.rs:3665:            started.elapsed() < Duration::from_secs(5),
./src/consumer.rs:6137:        let start = std::time::Instant::now();
./src/consumer.rs:6144:        let elapsed = start.elapsed();
./src/component.rs:1405:                            next_at: Instant::now(),
./src/component.rs:1429:                        let now = Instant::now();
./src/component.rs:1555:                                let next = Instant::now() + Duration::from_secs(delay_secs);
./src/component.rs:3859:            let start = std::time::Instant::now();
./src/component.rs:3861:                if start.elapsed() >= deadline {
./src/component.rs:4147:                next_at: Instant::now(),
./src/component.rs:5422:        let entered = Instant::now();
./src/component.rs:5431:            entered.elapsed() < Duration::from_secs(1),
./src/component.rs:5433:            entered.elapsed()
./src/component.rs:5469:        let entered = Instant::now();
./src/component.rs:5482:        let elapsed = entered.elapsed();
./src/component.rs:5539:        let start = Instant::now();
./src/component.rs:5543:        let elapsed = start.elapsed();
./src/component.rs:5605:        let start = Instant::now();
./src/component.rs:5609:        let elapsed = start.elapsed();
```

23/23 hits mapped (1→keep, 2→out-of-class, 3-4→out-of-class, 5→out-of-class,
6→keep, 7-8→out-of-class, 9-11→out-of-class, 12→out-of-class, 13→keep,
14→out-of-class, 15→out-of-class, 16→keep, 17→out-of-class, 18→out-of-class,
19→out-of-class, 20-21→out-of-class, 22-23→out-of-class).

## Completeness check (`audit_completeness_check`)

- Primary hits: 23 — every one has a row above (keep / out-of-class). Zero
  unmatched.
- Supplement hits (27 lines) resolve to 25 additional bound sites, each with
  its own row: `consumer.rs` 1812, 4374, 4413, 4526, 5806, 5822, 5876, 5899,
  5909, 5955, 6053, 6147, 6151, 6172 (14); `config.rs` 2530, 2532 (2);
  `component.rs` 3778, 3870, 5484, 5488, 5545, 5549, 5611, 6126, 6205 (9).
  The remaining 2 supplement lines are the same site as a primary hit
  (`consumer.rs:3665`, `component.rs:5431`). Zero unmatched.
- Total distinct rows: 48 = 4 relax + 9 keep + 35 out-of-class.
- All four in-class sites are marked **relax** with the exact new bounds:
  40 ms (`component.rs:5484`), 50 ms (`component.rs:5545`), 50 ms
  (`component.rs:5611`), 1990 ms (`consumer.rs:6147`).
- Every keep row shows a margin ≥ 5 ms (smallest: 950 ms).
