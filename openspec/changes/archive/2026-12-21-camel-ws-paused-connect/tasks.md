# Tasks: camel-ws-paused-connect

<!-- Single-phase change. Design: openspec/changes/camel-ws-paused-connect/design.md (blessed, sha256:ffeb4a39…). All work in crates/components/camel-ws/src/client_consumer_tests.rs (test module included via #[path] from client_consumer.rs:606). Line numbers below are pre-change originals from commit 9d078deef^ (main a261b425f); they shift as tasks land — steps anchor on test fn names, never raw lines.
EXECUTION ENVIRONMENT: run every command inside this worktree (NEVER the main checkout); wrap project toolchain commands in `nix develop -c …` when `$IN_NIX_SHELL` is unset. Note: `grep -c PATTERN file` exits 1 when the count is 0 — a zero match is the EXPECTED result in several checks below; do not let a scripted `&&` chain treat exit 1 as failure. -->

## crates/components/camel-ws

### Task 1.1: Baseline + convert the 6 no-reconnect paused tests to late-pause

Baseline measurement first, then convert the six paused tests that have NO
gated reconnect wait (design.md audit rows: 1685, 1738, 1939, 1980, 2027,
2110).

**Files:**
- `crates/components/camel-ws/src/client_consumer_tests.rs` (modified)

**Steps:**
1. Record the BEFORE baseline in the task report: `cargo test -p
   camel-component-ws --lib` full output tail — expected `201` collected /
   all pass on Linux (the flake is macOS-only; rc-h8ol3). Also record
   `grep -c '#\[ignore\]' crates/components/camel-ws/src/client_consumer_tests.rs`
   (expected `0`).
2. For each of the six tests below, change ONLY the attribute
   `#[tokio::test(start_paused = true)]` → `#[tokio::test]` and insert clock
   control exactly as specified (no other line changes; test fn names and
   assertion sets stay byte-identical):
   - `control_frames_reset_idle_no_reconnect_no_exchanges` (orig :1685): the
     `start()` at orig :1707 sits INSIDE `for kind in ["ping", "pong"]`, so
     insert `tokio::time::pause();` as a new statement immediately AFTER the
     `assert_eq!(*state_rx.borrow_and_update(), ClientConnState::Connected);`
     of each loop pass (no `.await` between start returning and the pause),
     and insert `tokio::time::resume();` as the LAST statement of each loop
     pass, immediately after `server.handle.abort();` — giving exactly two
     strict-alternating pause/resume cycles. Write exactly ONE
     `tokio::time::pause();` and ONE `tokio::time::resume();` in the source
     (both inside the loop body; each executes once per pass) — do NOT write
     them twice. The second pass's `spawn_recording_server` + `start()` must
     therefore run on real time.
   - `idle_window_pauses_during_pending_delivery` (orig :1738): insert
     `tokio::time::pause();` immediately after the post-start `Connected`
     assert (orig :1750).
   - `defaults_zero_idle_arms_no_timeout` (orig :1939): same insertion
     pattern, after the Connected assert (orig :1951).
   - `heartbeat_sends_ping_at_interval_and_keeps_reading` (orig :1980): same,
     after the Connected assert (orig :1992).
   - `pending_delivery_skips_heartbeat_tick` (orig :2027): same, after the
     Connected assert (orig :2046). THE CI-FLAKE TEST (rc-h8ol3).
   - `defaults_zero_heartbeat_sends_no_ping` (orig :2110): same, after the
     Connected assert (orig :2122).
3. Placement rule (design.md Approach step 3, INVARIANT step 4): no `.await`
   may appear between `consumer.start(ctx).await…` returning and the inserted
   `tokio::time::pause();`; the pause must precede every `step()` call and
   every `tokio::time::Instant::now()` read in the test body.

**Tests:** (executable spec — existing test fns, contracts per blessed
design; names unchanged)
- `control_frames_reset_idle_no_reconnect_no_exchanges`: setup real
  recording server per pass → action: pass 1 and pass 2 each run
  `start()` on REAL clock then pause → assert: identical 10×2s step loop,
  `!state_rx.has_changed()`, `Connected` throughout, `rx.try_recv()` Empty;
  runtime must NOT panic "time is already frozen" / "time is not frozen"
  (proves the two cycles alternate correctly). Command:
  `cargo test -p camel-component-ws --lib control_frames_reset_idle_no_reconnect_no_exchanges`.
- `idle_window_pauses_during_pending_delivery`: setup cap-1 channel + 3s
  idle → action: start real, pause, drive f1/f2 and 4×1s steps → assert:
  identical assertion set (rx.len()==1, Connected during pending, f1/f2/f3
  order, idle restarts). Command:
  `cargo test -p camel-component-ws --lib idle_window_pauses_during_pending_delivery`.
- `defaults_zero_idle_arms_no_timeout`: setup silent server, zero idle →
  action: start real, pause, 10×1s steps → assert: `Connected` at every step.
  Command: `cargo test -p camel-component-ws --lib defaults_zero_idle_arms_no_timeout`.
- `heartbeat_sends_ping_at_interval_and_keeps_reading`: setup 1s heartbeat →
  action: start real, pause, 900ms step then 1.1s → assert: ping_count==1
  then >=2, then `after-ping` delivered. Command:
  `cargo test -p camel-component-ws --lib heartbeat_sends_ping_at_interval_and_keeps_reading`.
- `pending_delivery_skips_heartbeat_tick`: setup nodelay server + cap-1
  channel + gauge → action: start real, pause, t1/t2 park, 2×1s steps →
  assert: identical set (rx.len()==1, gauge.total()==2, ping stability
  pings_before_park, t1 then t2 in order). Command:
  `cargo test -p camel-component-ws --lib pending_delivery_skips_heartbeat_tick`.
- `defaults_zero_heartbeat_sends_no_ping`: setup zero heartbeat → action:
  start real, pause, 5×1s steps → assert: server records empty. Command:
  `cargo test -p camel-component-ws --lib defaults_zero_heartbeat_sends_no_ping`.
- expected: all six PASS after the change (they already pass on Linux before
  it; the change removes the macOS paused-connect race, asserted indirectly
  by `start must succeed` never firing the 500ms timeout).

**Acceptance:**
- `cargo test -p camel-component-ws --lib <name>` exits 0 for each of the
  six tests above.
- Machine diff-shape proof — run:
  `git diff -U0 -- crates/components/camel-ws/src/client_consumer_tests.rs | grep -E '^[-+][^-+]' | sed -E 's/^([-+])\s*/\1/' | sort | uniq -c`
  After Task 1.1 the output must be EXACTLY these four lines, nothing else:
  `6 -#[tokio::test(start_paused = true)]`, `6 +#[tokio::test]`,
  `6 +tokio::time::pause();`, `1 +tokio::time::resume();`
  (the single written resume is 1685's, inside the loop body, executing
  twice). Any other added/removed line — assertion edits, comment edits,
  renames — fails this task.
- `grep -c '#\[ignore\]'` on the file unchanged from baseline (0).
- `cargo fmt --check --all` exit 0.

- [x] 1.1

### Task 1.2: Convert the 3 gated-reconnect paused tests (pause + resume cycles)

Convert the three paused tests that wait for a GATED reconnect handshake
(design.md audit rows: 1555, 1609, 1815) per the C2 safety detail (step 100ms
< 500ms connect_timeout; resume straight after the observing break, no
`.await` between).

**Files:**
- `crates/components/camel-ws/src/client_consumer_tests.rs` (modified)

**Steps:**
1. `idle_expiry_reconnects_from_connect_silence` (orig :1555): attribute →
   `#[tokio::test]`; insert `tokio::time::pause();` immediately after the
   post-start Connected assert (orig :1571); insert `tokio::time::resume();`
   on the line DIRECTLY ABOVE `server.release_handshake();` (orig :1590,
   after any comment lines) — the single anchor. NOT inside the loop body:
   a literal post-`break` insertion is unreachable and trips
   `unreachable_code` under `-D warnings`. The statements between the loop
   and `release_handshake()` (the `seen` expect and the `30..=32` assert)
   are synchronous — no `.await` — so the no-await invariant holds. Keep the
   `tokio::time::timeout(5s)` Connected wait unchanged; NO re-pause (no
   steps follow — the test ends with the metrics assert + cancel + abort on
   real time).
2. `idle_fires_at_mark_despite_own_pings` (orig :1609): attribute →
   `#[tokio::test]`; insert `tokio::time::pause();` immediately after
   `consumer.start(ctx).await…` returns (orig :1630) and BEFORE
   `let t0 = tokio::time::Instant::now();` (orig :1631) — the Connected
   assert (orig :1632) is synchronous, so the invariant (no `.await` between
   start returning and the pause) holds either side of it; insert
   `tokio::time::resume();` on the line DIRECTLY ABOVE
   `server.release_handshake();` (orig :1666, after any comment lines) — the
   single anchor; the `first_seen` expect and `elapsed` asserts between the
   loop and it are synchronous, so the invariant holds. Keep the 5s
   Connected wait, metrics assert, cancel, abort unchanged (no re-pause).
3. `idle_expiry_logs_warn_with_interval_and_redacted_url` (orig :1815):
   attribute → `#[tokio::test]`; insert `tokio::time::pause();` after the
   post-start Connected assert (orig :1831); phase 1 (idle-driven): insert
   `tokio::time::resume();` on the line DIRECTLY ABOVE
   `server.release_handshake();` (orig :1846, after any comment lines) —
   single anchor, the `idle_expiry_step` assert between loop and release is
   synchronous (no `.await`) — and keep the 5s Connected wait; then insert
   `tokio::time::pause();` immediately before the polite-Close phase
   (`server.send_close_on_command();` at orig :1856, whose 40×100ms steps run
   paused); phase 2 (close-driven): insert `tokio::time::resume();` on the
   line DIRECTLY ABOVE `server.release_handshake();` (orig :1869) — single
   anchor, the `close_reconnecting` assert is synchronous; keep the 5s wait,
   `consumer.stop()`, and ALL log-capture assertions unchanged. Strict
   alternation: pause, resume, pause, resume (two cycles).
4. Run the three tests individually (commands in Tests block); each must
   pass.

**Tests:** (executable spec — existing test fns, contracts per blessed
design; names unchanged)
- `idle_expiry_reconnects_from_connect_silence`: setup silent server (gated
  reconnects) + 3s idle → action: start real, pause, idle-expiry step loop,
  break on Reconnecting, resume, release permit, wait → assert: identical
  set (Reconnecting first seen in steps 30..=32, Connected returns, exactly
  2 metric attempts). Command:
  `cargo test -p camel-component-ws --lib idle_expiry_reconnects_from_connect_silence`.
- `idle_fires_at_mark_despite_own_pings`: setup silent-after-frame server +
  1s heartbeat/3s idle → action: start real, pause before t0, 29×100ms then
  observing loop, break, resume, release, wait → assert: identical set
  (Connected at 2.9s, idle elapsed in [3.0s, 3.2s], Connected returns, 2
  attempts). Command:
  `cargo test -p camel-component-ws --lib idle_fires_at_mark_despite_own_pings`.
- `idle_expiry_logs_warn_with_interval_and_redacted_url`: setup silent server
  + tracing capture → action: start real, pause, phase 1 resume/release/wait,
  re-pause, close-phase steps, resume/release/wait, stop → assert: identical
  set (exactly one idle WARN naming `idle=3s` + redacted URL, zero
  disconnect WARNs, exactly one disconnect INFO, url field present).
  Command:
  `cargo test -p camel-component-ws --lib idle_expiry_logs_warn_with_interval_and_redacted_url`.
- expected: all three PASS after the change; runtime must NOT panic
  "time is not frozen"/"time is already frozen" (proves strict alternation).

**Acceptance:**
- The three per-test commands exit 0.
- Machine diff-shape proof — the same
  `git diff -U0 … | grep -E '^[-+][^-+]' | sed -E 's/^([-+])\s*/\1/' | sort | uniq -c`
  command as Task 1.1 now shows EXACTLY: `9 -#[tokio::test(start_paused =
  true)]`, `9 +#[tokio::test]`, `10 +tokio::time::pause();` (6 from 1.1,
  1 each for 1555/1609, 2 for 1815), `5 +tokio::time::resume();` (1685,
  1555, 1609 once each, 1815 twice). Any other line fails this task. This
  single check also proves names, assertions and scope are untouched.
- `cargo fmt --check --all` exit 0.

- [x] 1.2

### Task 1.3: Verification — counts, stress, lane suite, lint gates

**Files:** (none — verification only)

**Steps:**
1. Full lib suite: `cargo test -p camel-component-ws --lib` — record the
   AFTER count in the task report; expect `201` lib tests collected, all
   passing (matches BEFORE baseline from Task 1.1).
2. Stress the fixed flake test: `for i in $(seq 1 20); do cargo test -p
   camel-component-ws --lib pending_delivery_skips_heartbeat_tick || break;
   done` — record N/20 passes; expect 20/20.
3. Stress the double-cycle test: `for i in $(seq 1 10); do cargo test -p
   camel-component-ws --lib control_frames_reset_idle_no_reconnect_no_exchanges
   || break; done` — expect 10/10.
4. Lane suite: `cargo test -p camel-component-ws` (AGENTS.md COMPONENT LANES
   row) — exit 0.
5. No-new-ignore proof: `grep -c '#\[ignore\]'
   crates/components/camel-ws/src/client_consumer_tests.rs` — equal to the
   Task 1.1 baseline (0; remember grep exits 1 on a zero count — that is the
   expected outcome here). Paused-remainder proof: `grep -c 'start_paused'
   crates/components/camel-ws/src/client_consumer_tests.rs` — expected `0`
   (no test brings up a connection under paused time anymore; note the same
   grep-exit-1 trap).
6. `cargo fmt --check --all` exit 0; `cargo clippy -p camel-component-ws
   --all-targets -- -D warnings` exit 0.
7. Gate registry sweep: `bash scripts/gates-local.sh` in this worktree
   (default skips apply: network/docs gates — lint-commits, doc-guide-test,
   cargo-audit — stay with CI) — record the exit code and the report tail in
   the task report; expected exit 0 with no exemption needed for this change
   (test-file-only diff).
8. Production-file isolation proof: `git -C . diff --stat` — the ONLY source
   file changed is `crates/components/camel-ws/src/client_consumer_tests.rs`
   (plus the openspec change dir).

**Tests:** (executable verification commands, not new test code)
- Full lib run: `cargo test -p camel-component-ws --lib` → expected:
  `201 passed` (count parity with baseline; no new tests, none removed).
- Stress runs per Steps 2–3 → expected 20/20 and 10/10.
- Lane run per Step 4 → expected exit 0.
- Gate sweep per Step 7 → expected exit 0, report shows the touched crate's
  lane rows green.

**Acceptance:**
- All commands above recorded with exit codes in the task report.
- Lib test count AFTER == BEFORE (201).
- Stress loops: 20/20 and 10/10.
- `start_paused` count in the test file == 0; `#[ignore]` count unchanged
  (0).
- Gate sweep `bash scripts/gates-local.sh` exit 0 (or N/A/pre-existing
  exemptions explicitly enumerated in the task report).
- Diff touches no production file.
- rc-h8ol3 closure wording for the park report: the Linux stress runs prove
  the change breaks NOTHING; the flake fix is proven STRUCTURALLY (by
  `start_paused == 0` + the placement rule — bring-up no longer races
  auto-advance). macOS confirmation lands with the next CI Weekly
  `macos-latest` leg; record exactly that in the report, not "stress-passed
  therefore fixed".

- [x] 1.3
