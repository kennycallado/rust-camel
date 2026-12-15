# Tasks: route-server-timing

Single-phase, test-only change. Every task below carries the e_opus ruling
conditions (2026-12-13, cap exception bound to
`sha256:77e7d873bd9d6d8707e0da2b7acf87d18f7a34844b3fb037fc19bf5b212d72ec`)
as acceptance criteria. Dispatch order is STRICTLY 1.1 → 1.2 → 1.3:
Task 1.1 introduces `wait_for_drained_marker` and the ordering helpers
Task 1.2 reuses, and Task 1.3 runs the probes/load/gates against the
completed implementation of both.

## camel-cli tests

### Task 1.1: De-flake `route_server_drains_inflight_request` — configured drain budget, generous probe deadlines, ordering proof

**Files:**
- `crates/camel-cli/tests/compiled_artifact_test.rs` (modified)

**Steps:**
1. Add `const SLOW_DELAY_MS: u64 = 25_000;` (e_opus consumer-timeout ruling
   2026-12-15: gives the lag margin most of the room — 8.6 s over the
   clean-run observed max 16.39 s — while staying 5 s under the 30 s
   consumer timeout; the const carries a DOC COMMENT citing
   `16.39 s < delay < 30 s consumer timeout` — the 30 s bound is
   camel-http's `CONSUMER_REQUEST_TIMEOUT`, lib.rs:1534, hard, no
   override) and `const DRAIN_CONFIG_TOML:
   &str = "drain_timeout_ms = 60000\n";` near the drain-test helpers
   (below [`COMPLETED_ROUTE_REPORT`], above [`free_port`]).
2. Add a private helper
   `fn compile_and_deploy_listener_config(doc: &str, config_toml: Option<&str>) -> Result<(tempfile::TempDir, PathBuf), String>`
   next to [`compile_and_deploy_listener_files`]: same shape as
   [`compile_and_deploy_listener_files`] (fresh source tempdir under
   `fixture_root()`, write `rest.yaml`), additionally write `Camel.toml`
   with `config_toml`'s bytes when `Some`, and compile via
   `compile_full(src.path(), "rest.yaml", "rest.bin", &[], Some("Camel.toml"), &[])`
   when the config is `Some` (via `Some` only when present, `None` and the
   plain `compile` otherwise), then `deploy_artifact` as today. Do NOT
   change `compile_and_deploy_listener_files`'s signature or any existing
   call site.
3. Change `drain_inflight_flow`: call
   `compile_and_deploy_listener_config(&slow_rest_doc(port, SLOW_DELAY_MS), Some(DRAIN_CONFIG_TOML))`
   (delay 3000 → SLOW_DELAY_MS = 25 s; everything else identical: free
   port, spawn with `--report drain.json`, wait `context started` 60 s,
   request thread, wait `slow-enter` tight 20 s, SIGTERM, response check,
   exit check, report check).
4. Add
   `fn http_get_with_read_timeout(port: u16, path: &str, read_timeout: Duration) -> Option<(u16, String)>`
   — the exact body of today's `http_get` but with
   `set_read_timeout(Some(read_timeout))`; keep `fn http_get` as a
   2-arg delegate passing `Duration::from_secs(5)` (all other call sites
   unchanged). In the request thread of `drain_inflight_flow`, call
   `http_get_with_read_timeout(port, "/api/slow", Duration::from_secs(90))`.
5. In `drain_inflight_flow`, raise the response wait
   `rx.recv_timeout(Duration::from_secs(20))` → `Duration::from_secs(90)`
   (keep the `Ok(Some((200, body))) if body.contains("slow-pong")` guard
   and both error arms) and the exit wait
   `wait_exit_code(&mut child, Duration::from_secs(30))` →
   `Duration::from_secs(90)` — the child exit deadline ≥ drain budget +
   delay = 60 s + 25 s = 85 s (90 s gives headroom; record this
   arithmetic in the doc comment). MANDATORY 408 RIDER (e_opus
   consumer-timeout ruling): in the `Ok(other)` arm, when the observed
   response is `Some((408, _))`, the failure message MUST name
   `CONSUMER_REQUEST_TIMEOUT` (camel-http, lib.rs:1534, 30 s, hard) as
   the cause — CONSUMER_REQUEST_TIMEOUT is a WHOLE-DISPATCH timeout (it
   bounds the entire request handling, not a single stage, and can fire
   after the delay completes but before dispatch returns), so a 408 is a
   harness-config defect, never a drain defect.
6. Add the ordering proof after the report assertion, before `Ok(())`:
   introduce the private helper `fn wait_for_drained_marker(drained: &Drained, marker: &str, timeout: Duration) -> bool`
   HERE (Task 1.2 reuses it for the `forcing exit` capture): poll the
   drained buffers for the marker at 5 ms steps up to the timeout (same
   shape as `wait_for_marker_tight` minus the child-death check — the
   detached `spawn_drained` readers can transiently miss lines). Then:
   bounded-poll (5 s) for the captured line containing `slow-enter` and
   the line containing `Received SIGTERM`, parse each line's leading
   UNBRACKETED RFC3339 stamp (`2026-12-13T18:17:55.213423Z` at line
   start; 6-digit fraction) with
   `chrono::DateTime::parse_from_rfc3339(stamp)?.timestamp_nanos_opt()`
   (chrono is an existing camel-cli dependency, Cargo.toml line 29; NO
   truncation to milliseconds — a same-millisecond reversal would round
   to 0 and wrongly pass). Compare at FULL nanosecond precision: the raw
   delta `t_sigterm_nanos - t_slow_enter_nanos` MUST satisfy
   `0 <= delta && delta < ORDERING_WINDOW_NANOS` where
   `const ORDERING_WINDOW_MS: i64 = SLOW_DELAY_MS as i64;` (e_opus
   evidence ruling: window ≡ configured delay (SLOW_DELAY_MS); a delta
   ≥ delay means the exchange had completed before the signal, so the
   run is non-evidence by construction, not a flake) and the window in
   nanos is `ORDERING_WINDOW_MS * 1_000_000` (2026-12-13 ruling
   condition 4 with the lower bound REJECTING — a negative delta is an
   Err naming both stamps, never clamped or skipped); a missing marker
   after the bounded poll or an unparseable stamp returns `Err` naming
   the raw lines; a window violation returns `Err` naming the measured
   delta. Add THREE helper unit tests in the same file (UNCHANGED by the
   evidence rulings — they exercise the parse/compare helper, not the
   window magnitude):
   `ordering_stamp_parse_rejects_reversed_pair` (slow-enter 00:00:02Z,
   SIGTERM 00:00:01Z → negative delta → the ordering check errors);
   `ordering_stamp_parse_rejects_same_millisecond_reversal` (slow-enter
   `…55.213423Z`, SIGTERM `…55.213100Z` — the same millisecond with
   reversed microseconds → NEGATIVE nanos delta → errors; millis
   truncation would wrongly pass this as 0);
   `ordering_stamp_parse_handles_midnight_rollover` (slow-enter
   23:59:59.900Z, SIGTERM next-day 00:00:01.100Z → positive ~1.2 s delta
   → passes the window) — proving full-date, full-precision parsing.
7. Update the `drain_inflight_flow` and
   `route_server_drains_inflight_request` doc comments: the 25 s delay
   (SLOW_DELAY_MS), the configured 60 s drain budget (PROSE ONLY — do not
   write the literal TOML string in the comment; the acceptance counts
   exactly one literal), the 90 s probe read timeout, the ordering proof
   (signal consumed inside the delay window ⇒ the request was provably
   in flight), the budget arithmetic RECORDED per the evidence ruling —
   signal arrives ≤ 25 s after slow-enter → ≤ 25 s of drain left under
   the 60 s budget; the 90 s probe read timeout covers 25 s delay + 60 s
   squeeze lag (5 s spare); the child exit deadline is 90 s ≥ drain
   budget 60 s + delay 25 s = 85 s — cost ≈ +15 s per drain-test run, and
   bd rc-vviig.

**Tests:** (executable spec)
- `route_server_drains_inflight_request`: fresh port →
  `slow_rest_doc(port, SLOW_DELAY_MS)` (25 s)
  + `Camel.toml` `drain_timeout_ms = 60000` compiled via
  `compile_full(..., Some("Camel.toml"), ...)` → boot → GET `/api/slow` on a
  thread → `slow-enter` observed → SIGTERM → assert 200 + `slow-pong` body,
  exit 0, exact `COMPLETED_ROUTE_REPORT`, and
  `0 <= T(Received SIGTERM) - T(slow-enter) < ORDERING_WINDOW_MS`
  (≡ SLOW_DELAY_MS = 25000 ms) parsed from the
  artifact's own captured stamps. Command:
  `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compiled_artifact_test route_server_drains_inflight_request`.
  Expected: green isolated (the pre-fix flow is unchanged in meaning).
- Sibling regression guard: `route_server_drains_backpressured_client` and
  `route_server_serves_listener_until_sigterm` unchanged and green.
  Command:
  `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compiled_artifact_test route_server`.
  Expected: all 8 `route_server` tests green.
- Mutation probe M2 (e_opus condition 5, local, NOT committed): temporarily
  change `DRAIN_CONFIG_TOML` to `drain_timeout_ms = 1000\n`, run the owning
  test → it MUST fail red (the 25 s exchange exceeds the 1 s budget and is
  dropped → `http_get` sees a closed connection / non-200 → `Ok(other)`
  arm). EXCLUSION (consumer-timeout ruling): a `Some((408, _))` outcome is
  NOT M2 drain-drop evidence — 408 is the whole-dispatch
  `CONSUMER_REQUEST_TIMEOUT` firing (a harness-config defect, reported by
  the 408 rider), so M2's recorded failure must be a NON-408 outcome (the
  pre-amendment probe observed `Some((503, Service Unavailable))`).
  Re-run to confirm on the amended code (e_opus evidence ruling).
  Record the exit code in the park. Revert the constant before committing.

**Acceptance:**
- Owning test green isolated; the 8-test `route_server` family green plus
  the three new ordering-helper unit tests green.
- `grep -c "drain_timeout_ms = 60000" crates/camel-cli/tests/compiled_artifact_test.rs` == 1
  (the constant only — doc comments say it in prose, not as the literal TOML).
- `grep -n "http_get_with_read_timeout(port, \"/api/slow\", Duration::from_secs(90))"` and
  `grep -n "rx.recv_timeout(Duration::from_secs(90))"` each find exactly one
  drain-flow site (two NEW 90 s waits in `drain_inflight_flow`; two OTHER
  pre-existing `Duration::from_secs(90)` sites at :3566/:3650 are untouched
  and not counted).
- Ordering assertion present at FULL precision with both bounds:
  `grep -c "timestamp_nanos_opt" crates/camel-cli/tests/compiled_artifact_test.rs` == 1
  (the parse site — full nanosecond precision) and
  `grep -c "timestamp_millis" crates/camel-cli/tests/compiled_artifact_test.rs` == 0
  (millis truncation must not exist anywhere — a same-millisecond reversal
  would round to 0 and wrongly pass), plus
  `grep -c "ORDERING_WINDOW_MS" crates/camel-cli/tests/compiled_artifact_test.rs` ≥ 2
  (the `const ORDERING_WINDOW_MS: i64 = SLOW_DELAY_MS as i64;` definition
  and the nanosecond window derivation it feeds) and
  `grep -c "SLOW_DELAY_MS" crates/camel-cli/tests/compiled_artifact_test.rs` ≥ 3
  (the const definition, the `slow_rest_doc(port, SLOW_DELAY_MS)` call,
  and the `ORDERING_WINDOW_MS` derivation), and ALL THREE parser tests:
  `grep -c "fn ordering_stamp_parse_" crates/camel-cli/tests/compiled_artifact_test.rs` == 3
  (reversed pair, same-millisecond reversal, midnight rollover).
- No stale window literals (e_opus consumer-timeout ruling: word-boundary
  form so the rollover fixture timestamp `…00:00:01.100000Z` cannot match):
  `grep -cwE "10000|10_000" crates/camel-cli/tests/compiled_artifact_test.rs` == 0.
- The 408 rider present:
  `grep -c "CONSUMER_REQUEST_TIMEOUT" crates/camel-cli/tests/compiled_artifact_test.rs` ≥ 2
  (the `SLOW_DELAY_MS` doc-comment citation and the 408 failure message).
- All changes confined to `crates/camel-cli/tests/` (e_opus condition 2):
  the task's diff (`git -C . diff --name-only` before committing, then
  verified at park via `git -C . show --stat` on the change commits)
  touches ONLY that file — no `src/`, no manifests.
- `cargo fmt --check --all`, `cargo clippy -p camel-cli -- -D warnings` and
  the `--no-default-features --features flavor-regular,exec --all-targets`
  form exit 0 (run by the worker before reporting).
- `cargo xtask lint-test-sleep`, `cargo xtask lint-unwrap`,
  `cargo xtask lint-unbounded-wait`, `cargo xtask lint-no-free-port` exit 0.
- M2 probe evidence recorded (exit code + failure signature) in the park;
  constant reverted (`git diff` clean at commit time).

- [ ] 1.1

### Task 1.2: De-flake `route_server_second_signal_force_exits` — test-only boot latch with witness listeners, no retry

**Files:**
- `crates/camel-cli/tests/compiled_artifact_test.rs` (modified)

**Steps:**
1. Add constants next to [`SECOND_SIGNAL_TEST`]:
   `const LATCH_ENV: &str = "CAMEL_TEST_BOOT_LATCH_MARKER";`,
   `const LATCH_MARKER: &str = "from the embedded virtual store";`,
   `const CONFIRMED_FORCE_EXIT_MISS: &str = "CONFIRMED_FORCE_EXIT_MISS";`.
   The env key is READ ONLY inside `run_child` (e_opus condition 2) —
   `spawn_child` merely carries it through its existing `envs` parameter.
2. Add a `BootLatch` state struct (private, near the second-signal helpers):
   `caller_thread: std::thread::ThreadId`, `marker_seen: AtomicBool`,
   `int_fired: AtomicBool`, `term_fired: AtomicBool`. Add
   `const LATCH_FAIL_MARK: &str = "boot latch failed closed";` — EVERY
   latch-failure error path embeds this mark so the retry predicate can
   exclude them as a class.
3. In `run_child` (test-owned branch, e_opus condition 2), BEFORE
   `tokio::runtime::Runtime::new()`: if
   `std::env::var(LATCH_ENV).as_deref() == Ok(LATCH_MARKER)` then record
   `let caller = std::thread::current().id();` (the correct ThreadId API —
   `ThreadId::current()` does not exist, E0599) and install a global
   subscriber: `tracing_subscriber::registry().with(
   tracing_subscriber::fmt::layer().with_writer(LatchWriter(Arc<BootLatch>...))
   .with_filter(tracing_subscriber::filter::LevelFilter::INFO))`; on
   `try_init()` returning `Err`, eprint the LATCH_FAIL_MARK diagnostic
   naming the cause and `std::process::exit(3)` — FAIL CLOSED (a lost
   install race must never let boot proceed unwitnessed; do NOT silently
   drop the error). On success the runtime's own assembly uses
   `try_init()` (`camel-config/src/context_ext.rs:1069/:1166`) and fails
   silently, so this pre-installed subscriber wins for the child process.
   INFO covers the WARN the assertions grep. `LatchWriter` implements
   `tracing_subscriber::fmt::MakeWriter` forwarding every event to
   `std::io::stdout()`.
4. `LatchWriter` write path, on the first event whose message contains
   `LATCH_MARKER` (mark via `marker_seen.compare_exchange` so it fires
   exactly once), in this order:
   a. thread check FIRST (e_opus condition 3): if
      `std::thread::current().id() != latch.caller_thread` (the correct
      ThreadId API — `ThreadId::current()` does not exist, E0599), eprint
      a `route-server-timing boot latch: marker observed off the block_on
      caller thread` line (embedding LATCH_FAIL_MARK) and
      `std::process::exit(3)`;
   b. arm the witnesses ON the current runtime (the tracing call runs on
      the `block_on` caller, inside the runtime context): FIRST obtain
      `let handle = tokio::runtime::Handle::try_current();` — on Err (no
      runtime context) eprint the LATCH_FAIL_MARK diagnostic and
      `std::process::exit(3)`. Then construct
      `tokio::signal::unix::signal(SignalKind::interrupt())` and
      `SignalKind::terminate()` (the identical API the production streams
      use at `run.rs:296/:304`; multiple same-kind Signals are supported
      and each listener receives its own notification — the witnesses
      never consume the production streams' notifications): BOTH Signal
      constructions return `io::Result` — on ANY Err eprint the
      LATCH_FAIL_MARK diagnostic naming the cause and
      `std::process::exit(3)` (witness registration fails closed —
      unwitnessed boot is never allowed). `tokio::spawn` itself is
      INFALLIBLE (returns `JoinHandle`; tokio 1.54.1
      `src/task/spawn.rs:174`) — spawn the two witness tasks THROUGH THE
      VALIDATED HANDLE (`handle.spawn(async move { ... })`), each `recv()`-
      ing once and setting `int_fired`/`term_fired`;
   c. forward the complete event line to stdout inside a scoped block that
      writes, flushes, and DROPS the stdout lock before any waiting; if
      the write or flush returns `Err` (e.g. `BrokenPipe` — the fmt layer
      would swallow a returned `Err` and let boot continue), eprint the
      latch diagnostic and `std::process::exit(3)` (fail closed);
   d. bounded witness wait: loop at 5 ms steps up to 60 s until BOTH
      `int_fired` and `term_fired`; on timeout eprint
      `route-server-timing boot latch: witnesses did not both fire within
      60s` and `std::process::exit(3)` (fail closed — never boot
      unsupervised; no stopped orphan because there is no SIGSTOP);
   e. return — boot continues with both signals provably notified while
      boot was held before the shutdown wait.
5. Rewrite `second_signal_force_exit_flow`'s delivery section: change the
   flow's spawn to
   `spawn_child(SECOND_SIGNAL_TEST, deploy.path(), &artifact, &[],
   &[(LATCH_ENV, LATCH_MARKER)])` (the env rides the existing `envs`
   parameter; `spawn_child` itself is unchanged); keep the
   existing marker wait (`wait_for_marker_tight`, 30 s — the marker is
   released only after the witnesses are armed), and CLASSIFY the early
   failure: when the marker wait fails, check `child.0.try_wait()` — an
   already-exited child with code 3 returns `Err` embedding LATCH_FAIL_MARK
   and the child's captured output (no retry mark). Then deliver the pair
   as ONE `sh -c "kill -INT {pid} && kill -TERM {pid}"` (BOTH kill statuses
   checked via `&&` — the current code checks only the second), and
   CLASSIFY the pair-failure path too: when `pair.success()` is false,
   check `child.0.try_wait()` — an already-exited child with code 3
   (the latch raced the send and failed closed) returns `Err` embedding
   LATCH_FAIL_MARK and the captured output (no retry); a genuine
   kill-failure with a live child keeps a plain error. Keep
   `wait_exit_code(90 s)`, and change the exit-code handling: on
   `code == 3` return `Err` embedding LATCH_FAIL_MARK and the captured
   output; on `code == 0` return `Err` whose text STARTS with
   `CONFIRMED_FORCE_EXIT_MISS` followed by the exit-0 explanation and the
   captured output; other non-1 codes keep today's message.
6. Route ALL latch/miss failures AROUND the substring retry (e_opus
   condition 5 via the round-2 bless): change `with_bind_race_retry`'s
   retry predicate from `e.contains(BIND_RACE_MARK)` to
   `e.contains(BIND_RACE_MARK) && !e.contains(CONFIRMED_FORCE_EXIT_MISS)
   && !e.contains(LATCH_FAIL_MARK)` (captured output of a failed attempt
   can legitimately contain `Address already in use`); the second-signal
   test keeps `with_bind_race_retry(second_signal_force_exit_flow)` —
   bind races still retry, a confirmed miss and any latch fail-closed
   never do.
7. Bounded WARN capture after exit (the detached `spawn_drained` readers
   can miss a line the child already wrote): before the
   `captured.contains("forcing exit")` assertion, poll the drained buffers
   for `forcing exit` at 5 ms steps up to 5 s using the
   `wait_for_drained_marker` helper introduced in Task 1.1, then take a
   FRESH `drained.captured()` for the assertion text so the failure
   output includes the WARN line the poll just observed; on timeout the
   assertion fails with the captured output as today.
8. Update the `second_signal_force_exit_flow` and
   `route_server_second_signal_force_exits` doc comments: the latch
   mechanism, witness listeners, thread check, exit 3, no-retry rule, and
   bd rc-rgq6h.
9. Gate the latch machinery with `#[cfg(unix)]` (plan re-bless round 3
   fix): tokio's Unix signal API (`SignalKind`, `signal()`) is
   unavailable on non-Unix, and the rest of
   `compiled_artifact_test.rs` must still COMPILE there. Apply
   `#[cfg(unix)]` to: the latch constants (`LATCH_ENV`, `LATCH_MARKER`,
   `LATCH_FAIL_MARK`), `BootLatch` + `LatchWriter`, the latch hook inside
   `run_child` (the whole `if env == LATCH_MARKER` block, including the
   subscriber install and `caller` — `run_child` itself stays ungated),
   `second_signal_force_exit_flow` (the INT+TERM pair semantics are
   unix-only), and the `#[test] fn route_server_second_signal_force_exits`
   (its `#[test]` attribute stays; the fn is cfg-gated). No other test is
   touched; the drain flow (Task 1.1) has no Unix-only API and stays
   ungated.

**Tests:** (executable spec)
- `route_server_second_signal_force_exits`: fresh port → doc → compile →
  deploy → spawn with `LATCH_ENV=LATCH_MARKER` → marker observed (released
  post-arming) → `sh -c "kill -INT {pid} && kill -TERM {pid}"` → witnesses
  fire, latch releases, boot continues, shutdown select consumes one
  permit, force-exit guard consumes the other → assert exit 1 and the
  `forcing exit` WARN (bounded capture). Command:
  `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compiled_artifact_test route_server_second_signal_force_exits`.
  Expected: green isolated, deterministic across reruns.
- Sibling regression guard: `route_server_boot_signal_is_buffered` (same
  earliest-marker wait, NO latch env) unchanged and green.
  Command:
  `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --test compiled_artifact_test route_server`.
  Expected: all 8 `route_server` tests green.
- Mutation probe M1 (e_opus condition 5, local, NOT committed): temporarily
  edit `crates/camel-cli/src/commands/run.rs` to replace the guard body
  (`let force_exit = tokio::spawn(async move { ... });`) with
  `let force_exit = tokio::spawn(async {});` (a guard that can never
  fire), AND temporarily (a) append the bind-race text to the
  confirmed-miss error string (so the failure text contains BOTH
  `CONFIRMED_FORCE_EXIT_MISS` and `Address already in use` — simulating
  captured output that would smuggle a retry past the old predicate) and
  (b) add `eprintln!("M1-ATTEMPT");` as the FIRST line of
  `second_signal_force_exit_flow` (an attempt counter at FLOW ENTRY — the
  retry wrapper discards the first error and prints only the second, so
  counting boot markers can miss an attempt). Run the owning test → it
  MUST fail on the FIRST attempt: the output contains `M1-ATTEMPT` EXACTLY
  ONCE (count occurrences == 1 — two attempts would print it twice even
  though only the second error is printed), the printed failure carries
  `CONFIRMED_FORCE_EXIT_MISS`, and the bind-race text does NOT trigger a
  retry. Record the exit code, the failure signature, and the one-attempt
  count in the park. Revert run.rs and both test-file probe edits before
  committing (`git diff --exit-code` on src/; the test-file edits reverted
  too).

**Acceptance:**
- Owning test green isolated and green in the 8-test family run.
- The env key is read EXACTLY ONCE, in run_child (e_opus condition 2 —
  actual-read check, not string counts):
  `grep -n "var(LATCH_ENV)" crates/camel-cli/tests/compiled_artifact_test.rs`
  finds exactly one site, inside `run_child`; the task's diff (verified at
  park via `git -C . show --stat` on the change commits) touches ONLY
  `crates/camel-cli/tests/compiled_artifact_test.rs` — no `src/`, no
  manifests.
- Thread check present with the CORRECT API (no E0599):
  `grep -c "thread::current().id()" crates/camel-cli/tests/compiled_artifact_test.rs` == 2
  (run_child record + LatchWriter check) and
  `grep -c "ThreadId::current()" crates/camel-cli/tests/compiled_artifact_test.rs` == 0.
- Exit-3 fail-closed present on every latch path:
  `grep -c "process::exit(3)" crates/camel-cli/tests/compiled_artifact_test.rs` ≥ 5
  (subscriber-install failure, thread check, witness-setup failure,
  marker-write failure, witness timeout), and every such site's diagnostic
  embeds LATCH_FAIL_MARK.
- Retry bypass present:
  `grep -c "CONFIRMED_FORCE_EXIT_MISS" crates/camel-cli/tests/compiled_artifact_test.rs` ≥ 3
  and `grep -c "LATCH_FAIL_MARK" crates/camel-cli/tests/compiled_artifact_test.rs` ≥ 4
  (constant, per-path error texts, retry predicate).
- cfg(unix) gating present (plan re-bless round 3 fix):
  `grep -c "#\[cfg(unix)\]" crates/camel-cli/tests/compiled_artifact_test.rs` ≥ 3
  (the latch constants/structs/writer, the run_child hook, and the
  second-signal flow + test fn) and
  `grep -c "tokio::signal::unix" crates/camel-cli/tests/compiled_artifact_test.rs`
  counts only sites INSIDE cfg(unix)-gated items — the rest of the file
  must compile on non-Unix.
- M1 probe evidence recorded (exit code + first-attempt failure + the
  flow-entry attempt count `M1-ATTEMPT` == 1 — NOT a boot-marker count,
  which the retry wrapper's error-discard can hide — + the
  bind-race-injected text NOT triggering a retry) in the park; run.rs and
  the test-file probe edits reverted (`git diff --exit-code` clean on src/
  and the probe edit).
- `cargo fmt --check --all`, `cargo clippy -p camel-cli -- -D warnings` and
  the `--no-default-features --features flavor-regular,exec --all-targets`
  form exit 0 (run by the worker before reporting).
- `cargo xtask lint-test-sleep`, `cargo xtask lint-unwrap`,
  `cargo xtask lint-unbounded-wait` exit 0 (the 5 ms polls are the
  existing bounded pattern; the 60 s/5 s waits are bounded).

- [x] 1.2

  ACCEPTANCE RECORD (e_opus ship-12 ruling, 2026-12-15): **1.2 lands alone;
  Task 1.1 drain half (25 s ordering proof, listener config, slow route,
  parser tests) not landed — carried to rc-t1x40 with
  after-fix-fulld-3.log (delta 25.38 s)**. Landing commit `b29e2a200`
  (1.2-only diff vs base; drain side byte-identical to main-era; reviewer
  APPROVE-WITH-FINDINGS, records-only findings). Helper note (ruling
  Q2(c)): `wait_for_drained_marker` was authored under Task 1.1 and lands
  with 1.2 as its first consumer — name and doc kept as-is. Step-9
  alignment note: the plan's step 9 said to gate `LATCH_FAIL_MARK` with
  `#[cfg(unix)]`; the ship-12 landing leaves `LATCH_FAIL_MARK` and
  `CONFIRMED_FORCE_EXIT_MISS` UNGATED (the ungated `with_bind_race_retry`
  reads both — the consumer-timeout ruling's binding override), which is
  the correct landed state.

### Task 1.3: Mutation-probe M3, post-fix load evidence, gate sweep

**Files:**
- none committed (verification only; evidence recorded in the mission park)

**Steps:**
1. Mutation-probe re-runs on the AMENDED (25 s) code — all three, in M3 →
   M2 → M1 order, each local, NOT committed, each reverted to a clean tree
   (`git diff --exit-code`) before the next:
   - M3 (e_opus condition 5 + evidence ruling 2026-12-15 +
     consumer-timeout ruling): in `drain_inflight_flow`, temporarily insert
     `thread::sleep(Duration::from_millis(SLOW_DELAY_MS + 1_000));` (26 s)
     between the `slow-enter` wait and `send_signal`, run the owning drain
     test → the response completes (~T(slow-enter)+25 s) BEFORE the signal,
     the shutdown is idle, and the ordering assertion MUST fail with the
     measured delta ≥ 25000 ms. Record the exit code + the failure text.
   - M2 (per Task 1.1 Tests' M2 spec): temporarily change
     `DRAIN_CONFIG_TOML` to `drain_timeout_ms = 1000\n`, run the owning
     drain test → MUST fail red on the `Ok(other)` arm with a NON-408
     outcome (408 is excluded — it is the whole-dispatch consumer timeout,
     not drain-drop evidence). Record exit code + failure signature.
   - M1 (per Task 1.2 Tests' M1 spec): temporarily (a) replace the
     force-exit guard body in
     `crates/camel-cli/src/commands/run.rs` (:629-639) with
     `let force_exit = tokio::spawn(async {});`, (b) append the bind-race
     text to the confirmed-miss error string, (c) add
     `eprintln!("M1-ATTEMPT");` as the FIRST line of
     `second_signal_force_exit_flow`; run the owning force-exit test →
     MUST fail on the FIRST attempt: `M1-ATTEMPT` EXACTLY ONCE,
     `CONFIRMED_FORCE_EXIT_MISS` in the printed failure, the bind-race
     text NOT triggering a retry. Record exit code + count + signature.
     REVERT ALL EDITS after each probe: `git checkout --` on the touched
     files, `git diff --exit-code` clean (src/ MUST be clean — e_opus
     condition 1).
2. Post-fix load evidence (e_opus condition 6 + consumer-timeout ruling),
   all runs recorded to `/home/shared/tmp/route-server-timing/after-fix-*.log`,
   ONE run at a time (never two cargo runs in parallel), hogs cleaned up on
   BOTH success and failure (`trap ... EXIT`), and EACH run's cargo exit
   status captured verbatim into its log AND propagated after cleanup.
   Runs only on the committed 25 s code (the Task 1.1 amendment commit).
   NEW RULE (simplify ruling 2026-12-15): EVERY run counts; do not discard
   or retry any run. Any RED run (exit != 0 or a grep hit in step 3)
   blocks the mission: STOP and park with the log and the measured delta,
   whatever else was running. `pgrep -c -x cargo` before/after each shape
   is recorded for INFORMATION ONLY, never a gate.
   Substitute N with the literal run number in BOTH the log path and the
   echo line so every run writes a DISTINCT log (after-fix-fulld-1.log /
   -2.log / -3.log; after-fix-famA-1..10.log; after-fix-famC-1..10.log) —
   never reuse one file. The blocks are `set -e` safe: `set +e` guards the
   cargo invocation so a failure status is RECORDED, then PROPAGATED
   (`exit "$status"`) after the hog cleanup. Three shapes, fully
   executable (run from the worktree; the logs directory must exist);
   before and after each shape, record `pgrep -c -x cargo` (information
   only):
   - Shape run-D (full target; run it 3 times, N=1,2,3):
     ```sh
     LOG=/home/shared/tmp/route-server-timing/after-fix-fulld-N.log
     hogs=(); for i in $(seq 1 10); do sh -c 'while :; do :; done' & hogs+=("$!"); done
     trap 'kill "${hogs[@]}" 2>/dev/null' EXIT
     set +e
     taskset -c 0-1 cargo test -p camel-cli --no-default-features \
       --features flavor-regular,exec --test compiled_artifact_test \
       -- --test-threads=12 > "$LOG" 2>&1
     status=$?
     echo "run-D-N exit=$status" >> "$LOG"
     trap - EXIT; kill "${hogs[@]}" 2>/dev/null
     exit "$status"
     ```
   - Shape run-A (family; run it 10 times, N=1..10):
     ```sh
     LOG=/home/shared/tmp/route-server-timing/after-fix-famA-N.log
     hogs=(); for i in $(seq 1 8); do sh -c 'while :; do :; done' & hogs+=("$!"); done
     trap 'kill "${hogs[@]}" 2>/dev/null' EXIT
     set +e
     taskset -c 0-3 cargo test -p camel-cli --no-default-features \
       --features flavor-regular,exec --test compiled_artifact_test \
       route_server -- --test-threads=4 > "$LOG" 2>&1
     status=$?
     echo "run-A-N exit=$status" >> "$LOG"
     trap - EXIT; kill "${hogs[@]}" 2>/dev/null
     exit "$status"
     ```
   - Shape run-C (family; run it 10 times, N=1..10):
     ```sh
     LOG=/home/shared/tmp/route-server-timing/after-fix-famC-N.log
     hogs=(); for i in $(seq 1 10); do sh -c 'while :; do :; done' & hogs+=("$!"); done
     trap 'kill "${hogs[@]}" 2>/dev/null' EXIT
     set +e
     taskset -c 0 cargo test -p camel-cli --no-default-features \
       --features flavor-regular,exec --test compiled_artifact_test \
       route_server -- --test-threads=4 > "$LOG" 2>&1
     status=$?
     echo "run-C-N exit=$status" >> "$LOG"
     trap - EXIT; kill "${hogs[@]}" 2>/dev/null
     exit "$status"
     ```
   Every run counts: the sequence is 23 runs, each must exit 0; a red run
   blocks the mission (STOP and park with the log and the measured delta —
   the simplify ruling forbids discard-and-retry and forbids the
   contamination excuse).
3. Grep the after-fix logs for the failure events (e_opus condition 6 +
   consumer-timeout ruling: checked by grepping, not just final results):
   `never fired` (exit-0 after pair), `CONFIRMED_FORCE_EXIT_MISS` (a
   confirmed miss would carry it), the boot-latch fail-closed diagnostic
   `boot latch` (exit-3 events), AND the ordering-assertion failure
   `must be consumed inside` (a drain-window violation would carry it) —
   ALL must be 0 across every run; every test-result line must show
   0 failed (the full target is expected at 101 passed — 98 pre-existing +
   the 3 ordering unit tests — record the actual count). Record the
   greps' counts.
4. Gate sweep (e_opus condition 7, one sweep at a time, each recorded with
   its exit code, cwd = worktree, env
   `CARGO_TARGET_DIR=/home/shared/tmp/route-server-timing/target`,
   `TMPDIR=/home/shared/tmp`, `SCCACHE_CACHE_SIZE=12G`): the list below is
   mission order §Gates VERBATIM plus the camel-cli lane from AGENTS.md
   `## COMPONENT LANES`:
   - `cargo test -p camel-cli --no-default-features --features
     flavor-regular,exec --test compiled_artifact_test` (owning target,
     twice: isolated then under load)
   - `cargo test -p camel-cli --no-default-features --features
     flavor-regular,exec --lib`
   - `cargo clippy -p camel-cli -- -D warnings` and
     `cargo clippy -p camel-cli --no-default-features --features
     flavor-regular,exec --all-targets -- -D warnings`
   - `cargo fmt --check --all`
   - `cargo xtask lint-test-sleep`
   - `cargo xtask lint-unwrap`
   - `cargo xtask lint-context-citations`
   - `openspec validate route-server-timing --type change`
   - camel-cli lane:
     `cargo test -p camel-cli --no-default-features --features
     flavor-regular,exec --no-fail-fast`
5. Verify the working tree is clean after all probes are reverted
   (`git status --short` empty except the intended commits).
6. File the ruling Q3 p3 follow-up in bd (from the REPO ROOT, never the
   worktree):
   `bd create "drain-flow client must report which path produced the None" --description="compiled_artifact_test http_get collapses read-timeout / EOF-partial / parse failures into None, so a recurrence of rc-vviig yields no diagnosis. Return a typed outcome (timeout | EOF-partial | parse) from the drain-flow client." -t task -p 3 --deps discovered-from:rc-vviig --json`
   (e_opus ruling Q3; recorded in the park with the returned id).
7. Record the ruling Q3 residual in the park: the wild drain cause remains
   UNPROVEN — a diagnostic cannot prove a cause that did not fire in 21
   constructed iterations; the close-sentence for rc-vviig is
   "both None cliffs removed; wild cause unproven" (the master uses it at
   bd close time; this mission never closes bd).

**Tests:** (executable spec)
- after-fix-fulld-1/2/3.log: full target, run-D shape → 101 passed (98
  pre-existing + the 3 new ordering unit tests; record the actual count);
  0 failed; grep
  `never fired` == 0, `CONFIRMED_FORCE_EXIT_MISS` == 0, `boot latch`
  (fail-closed line) == 0.
- after-fix-famA-1..10.log / after-fix-famC-1..10.log: family, run-A /
  run-C shapes → 8 passed; 0 failed each (the ordering unit tests do not
  match the `route_server` filter); the same greps == 0 across all 20
  iterations.
- M3: drain test exits non-zero with the ordering-assertion message naming
  the measured delta ≥ 25000 ms (26 s sleep vs the 25 s window).
- Gate sweep: every gate exit code recorded; any failure is a
  mission-blocking defect.

**Acceptance:**
- 3/3 full-target runs green under load; ≥20/20 family iterations green
  (10 run-A + 10 run-C shapes); zero `never fired`, zero
  `CONFIRMED_FORCE_EXIT_MISS`, zero exit-3/latch diagnostics in the
  after-fix logs (grep-verified, not just exit codes).
- M3 probe evidence recorded (exit code + ordering-failure signature);
  sleep reverted (`git diff` clean).
- All mission-order gates + the camel-cli lane exit 0, one sweep at a
  time, each with its recorded exit code.
- Working tree clean at park time; `df -h /home/shared` ≥ 55 G before the
  sweep; `CARGO_TARGET_DIR` deleted at park.

- [ ] 1.3
