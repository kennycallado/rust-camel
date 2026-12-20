# Tasks: compiled-artifact-drain-flake

## camel-cli compiled_artifact_test drain flow (test-only)

### Task 1.1: Old-code deterministic evidence — P1 partial-file race and P2 lag chain on the pre-fix flow

**Files:**
- `crates/camel-cli/tests/compiled_artifact_test.rs` (modified TEMPORARILY; every edit reverted before reporting — the delay hooks must not ship)

**Steps:**
1. Confirm the working tree matches the blessed state (`git status --short` shows only the change dir; the flow still has `thread::sleep(Duration::from_millis(2500))` and `DRAIN_CONFIG_TOML = "drain_timeout_ms = 8000"` — the pre-fix state).
2. P1 repro (old code): in `drain_inflight_flow`, replace the single
   `std::fs::write(gate_dir.path().join("gate"), &gate_value)` with a split
   create/write exposing the partial window, guarded by a `TEMP EVIDENCE`
   comment:
   ```rust
   // TEMP EVIDENCE (reverted): hold the gate file open-but-empty to
   // expose the unlocked-poller partial read (P1).
   use std::io::Write as _;
   let mut gate_file = std::fs::File::create(gate_dir.path().join("gate"))
       .map_err(|e| format!("create gate: {e}"))?;
   thread::sleep(Duration::from_millis(200));
   gate_file.write_all(gate_value.as_bytes())
       .map_err(|e| format!("write gate: {e}"))?;
   gate_file.sync_all().map_err(|e| format!("sync gate: {e}"))?;
   drop(gate_file);
   ```
   (`gate_value` is a `String`; `write_all` needs `.as_bytes()`.)
3. Run `cargo test -p camel-cli --test compiled_artifact_test route_server_drains_inflight_request`
   with `CARGO_TARGET_DIR=/home/shared/tmp/compiled-artifact-drain-flake/target TMPDIR=/home/shared/tmp`.
   Record into the log: the exact command, its exit status, and the
   `test result:` line (which names `1` executed test). EXPECTED: FAIL
   with the 200-empty signature — panic text contains
   `in-flight request must complete 200 with the gate body inside the drain budget, got Some((200, ""))`.
   Save to `/home/shared/tmp/compiled-artifact-drain-flake/evidence/p1-old.log`.
   A run that fails to build or never reaches the hook is a HARNESS
   failure: fix and rerun — it is not a reproduction miss.
4. P2 repro (old code): revert the P1 hook; re-apply the 21 s parent lag
   before `send_signal(&child.0, "-TERM")` in `drain_inflight_flow` only
   (`thread::sleep(Duration::from_secs(21));` with a `TEMP EVIDENCE`
   comment). Run the same command with the same recording requirements
   (command + exit status + `test result:` line naming one executed
   test). EXPECTED: FAIL, same 200-empty signature
   (`got Some((200, ""))`). Save to
   `/home/shared/tmp/compiled-artifact-drain-flake/evidence/p2-old.log`.
5. CONTINGENCY (ruling Q2 "cause unproven"): applies ONLY after the test
   actually executed (a compile or setup failure is a HARNESS failure —
   fix it and rerun; it is never a reproduction miss). If an executed run
   does not show the expected 200-empty failure, save the log anyway,
   proceed to Task 1.2 with the fix shipped labeled "cause unproven" in
   the task report, and rc-lhxsv STAYS OPEN for master (do not fabricate
   a failure).
6. Revert ALL temporary edits: `git checkout -- crates/camel-cli/tests/compiled_artifact_test.rs`,
   then `git status --short` must show a clean test file. Verify
   `grep -c "TEMP EVIDENCE" crates/camel-cli/tests/compiled_artifact_test.rs` == 0.

**Tests:**
- name: `route_server_drains_inflight_request` (existing #[test], run under the temporary hooks)
- setup: pre-fix flow at commit c97960ca0 (blessed artifacts, unfixed test)
- action: run the single test with the P1 hook (step 2), then with the P2 hook (step 4)
- assert: both runs FAIL with `got Some((200, ""))` in the panic text
- command: `cargo test -p camel-cli --test compiled_artifact_test route_server_drains_inflight_request`
- expected: fail on old code (this task PROVES the failure); test file left byte-identical to c97960ca0 afterwards

**Acceptance:**
- `p1-old.log` and `p2-old.log` exist; EACH records the exact command, the exit status, and exactly one `test result:` summary naming ONE executed test with the 200-empty panic — OR, per the contingency (step 5), the logs record real executed runs and the task report says "cause unproven" (rc-lhxsv stays open; no fabricated failure)
- `git status --short` after the task shows NO modification to `crates/camel-cli/tests/compiled_artifact_test.rs`
- `grep -c "TEMP EVIDENCE"` over the test file returns 0

- [x] 1.1

### Task 1.2: Fix `drain_inflight_flow` — unreachable gate deadline, two-clock drain budget, atomic gate publish, post-ack barrier, sleep removed

**Files:**
- `crates/camel-cli/tests/compiled_artifact_test.rs` (modified)

**Steps:**
1. `gate_rest_doc` (around :3078): change the `poll_enrich` step's
   `timeout: 20000` to `timeout: 60000`. Update the doc comment above the
   fn: the 60 s deadline is unreachable before the process exits or the
   30 s consumer wall fires, so a timing breach surfaces loudly (408 /
   dropped connection / 503-class), never as a silent empty-200 reply.
2. `DRAIN_CONFIG_TOML` (around :2655): change to
   `const DRAIN_CONFIG_TOML: &str = "drain_timeout_ms = 25000\n";` and
   rewrite its doc comment to the two-clock model: 25000 ms bounds EACH
   route stop (StopRoute stop_budget, camel-core
   lifecycle/application/context_lifecycle.rs:264-273) AND, separately,
   the listener settlement (`settle_all`, camel-cli src/commands/run.rs:655-665)
   as sequential failure-guard windows; the pass path completes well
   inside the hard 30 s consumer wall (`CONSUMER_REQUEST_TIMEOUT`,
   camel-http lib.rs:1537 — bounds the HTTP handler, not socket egress;
   egress completes under the listeners' graceful shutdown).
3. In `drain_inflight_flow`: change the spawn to carry the log target —
   replace `&[]` (the envs argument of `spawn_child`) with
   `&[("RUST_LOG", "info,camel_component_direct=debug")]`. First VERIFY
   the target string: the `debug!` line lives in
   `crates/components/camel-direct/src/lib.rs:357` (crate
   `camel-component-direct`, default tracing target
   `camel_component_direct`); RUST_LOG reaches the artifact's EnvFilter
   (camel-config src/context_ext.rs:961) and `scrub_camel_env` strips
   only `CAMEL_*` (test :1281-1292). Note the reason in a comment.
4. Ack guard: change `wait_for_drained_marker(&drained, "Received SIGTERM", Duration::from_secs(20))`
   to `Duration::from_secs(30)` (failure guard, load headroom).
5. NEW barrier after the ack wait, before the gate write: wait for the
   intake-cancellation marker with the EXISTING bounded helper —
   `if !wait_for_drained_marker(&drained, "direct consumer stopped", Duration::from_secs(30)) { let captured = drained.captured(); return Err(format!("artifact never confirmed route-intake cancellation (`direct consumer stopped`):\n{captured}")); }`.
   With a comment stating exactly what the marker proves (the
   `direct:slow` consumer task observed the route-stop cancellation —
   camel-direct lib.rs:357 — so the reply, if produced, completes after
   intake cancellation, inside the shutdown sequence) and what it does
   NOT prove (the drain counter observing the exchange; marker logs
   before the consumer join returns, consumer_management.rs:804-835).
6. Delete the fixed delay entirely: remove the
   `// allow-test-sleep: M2-determinism gate delay (mission 731 / bd rc-t1x40): drain_timeout_ms=1000 must find the exchange still in flight when the 1 s budget expires`
   comment line AND the `thread::sleep(Duration::from_millis(2500));`
   under it. Replace with a comment: the gate is published only after the
   post-ack barrier, so the ordering proof is the marker wait, not a
   fixed delay (rc-t1x40 intent: exchange in flight at SIGTERM, reply
   after intake cancellation).
7. Atomic gate publish: replace
   `std::fs::write(gate_dir.path().join("gate"), &gate_value)`
   with
   ```rust
   // Atomic publish (P1): write a same-directory temp file, then rename.
   // The `fileName=gate` filter never matches `gate.tmp`, so the unlocked
   // poller can only ever observe the complete file (POSIX rename is
   // atomic).
   let gate_tmp = gate_dir.path().join("gate.tmp");
   std::fs::write(&gate_tmp, &gate_value)
       .map_err(|e| format!("write gate.tmp: {e}\nARTIFACT LOG:\n{}", drained.captured()))?;
   std::fs::rename(&gate_tmp, gate_dir.path().join("gate"))
       .map_err(|e| format!("publish gate: {e}\nARTIFACT LOG:\n{}", drained.captured()))?;
   ```
8. Update the `drain_inflight_flow` doc comment (around :3154-3163) and
   the `route_server_drains_inflight_request` doc comment (around
   :3261-3268) to the new sequence: boot -> GET -> `slow-enter` observed
   -> SIGTERM -> `Received SIGTERM` ack -> `direct consumer stopped`
   barrier -> atomic gate publish -> gate body in-flight response -> exit
   0 -> exact report; drain budget 25000 ms; poll deadline 60 s
   unreachable. Keep `with_bind_race_retry` semantics unchanged. ALSO fix
   the request-firing comment (around :3186-3195: "read timeout longer
   than the gate timeout + drain budget"), which the new budgets make
   false: the 35 s client read timeout is a failure guard sized above the
   30 s consumer wall that now bounds handler completion; the 60 s gate
   deadline is deliberately beyond any reachable path.
9. Do NOT touch: assertion lines (`body == gate_value`, exact
   `COMPLETED_ROUTE_REPORT`, exit-code checks), the WS twin
   (`ws_drain_flow`), `drain_backpressure_flow`, any `src/` file, any
   other test in the file.

**Tests:**
- name: `route_server_drains_inflight_request` (existing #[test])
- setup: fixed flow; artifact compiled with 60000 ms gate timeout and 25000 ms drain budget
- action: run the single test normally (no hooks)
- assert: passes; the in-flight response carries the gate body exactly (assertion text unchanged); exit 0; report exactly `{"kind":"route","status":"completed","error":null}`
- command: `cargo test -p camel-cli --test compiled_artifact_test route_server_drains_inflight_request`
- expected: pass

**Acceptance:**
- `grep -c "allow-test-sleep" crates/camel-cli/tests/compiled_artifact_test.rs` loses the drain-flow occurrence (the only remaining occurrences, if any, are in OTHER flows untouched by this task)
- `grep -n "thread::sleep(Duration::from_millis(2500))"` over the file returns nothing for `drain_inflight_flow`'s range (3070-3273)
- `git diff --stat` shows ONLY `crates/camel-cli/tests/compiled_artifact_test.rs`
- `cargo fmt --check -p camel-cli` exit 0
- `cargo clippy -p camel-cli --all-targets -- -D warnings` exit 0
- `cargo xtask lint-test-sleep && cargo xtask lint-unbounded-wait && cargo xtask lint-unwrap` exit 0 each (run from repo scripts root: `cargo xtask ...` inside the worktree)
- the test passes (command above)

- [x] 1.2

### Task 1.3: New-code evidence — P1/P2 pass on the fixed flow, then >= 20 consecutive passes under co-load with wall times

**Files:**
- `crates/camel-cli/tests/compiled_artifact_test.rs` (modified TEMPORARILY; every hook reverted — must not ship)
- `/home/shared/tmp/compiled-artifact-drain-flake/evidence/*.log` (evidence outputs, outside the repo)
- `/home/shared/tmp/compiled-artifact-drain-flake/coload-crate/` (throwaway compile-load crate + its loop script, outside the repo)

**Steps:**
0. Fixed-baseline guard: snapshot the fixed file —
   `cp crates/camel-cli/tests/compiled_artifact_test.rs /home/shared/tmp/compiled-artifact-drain-flake/evidence/fixed-test.rs.snapshot`.
   NOTE: Task 1.2's fix may be UNCOMMITTED at this point (the conductor
   may advance without a commit); the snapshot is therefore the
   authoritative fixed baseline, independent of git state. Restoration
   order is ALWAYS: apply hook -> run the test (record results even on
   failure) -> restore from the snapshot with `cp` -> `cmp` the test
   file against the snapshot, exit 0. NEVER restore before the run
   (that deletes the hook) and never rely on `git checkout --` alone.
1. P1-on-new: apply the split create/write hook from Task 1.1 step 2 on
   the FIXED publish path — create `gate.tmp`, sleep 200 ms mid-write,
   `write_all(gate_value.as_bytes())`, then rename onto `gate` (models
   the same preemption against the atomic publish). Run the single test;
   record into `p1-new.log`: the exact command, the exit status, and the
   `test result:` line naming ONE executed test (the ONE-TEST RULE
   applies to the hook runs P1/P2 and to each measured pass ONLY — the
   full-binary and lane runs in steps 5/6 record their own multi-test
   summaries). EXPECTED: `test result: ok`, exit 0 (the poller cannot
   observe `gate.tmp`). Restore from the snapshot + `cmp` exit 0.
2. P2-on-new: apply the 21 s pre-signal delay hook (Task 1.1 step 4
   shape) to the FIXED flow. Run the single test with the same recording
   requirements into `p2-new.log`. EXPECTED: `test result: ok`, exit 0
   (60 s deadline unreachable; response ~T0+21.5 s, inside the 30 s
   consumer wall). Restore from the snapshot + `cmp` exit 0.
3. Verify the restored baseline — THREE separate proofs:
   a. Hook removal: `cmp` vs the snapshot exit 0; `grep -c "TEMP EVIDENCE"` == 0.
   b. Assertion bytes vs PRE-FIX code (independent of commit state):
      `diff <(git show 42f85fa9b:crates/camel-cli/tests/compiled_artifact_test.rs | grep -F 'if body == gate_value') <(grep -F 'if body == gate_value' crates/camel-cli/tests/compiled_artifact_test.rs)`
      and the same for `grep -F 'report.trim() != COMPLETED_ROUTE_REPORT'` and
      `grep -F 'if code != 0'` — each diff must be EMPTY (assertion
      lines byte-identical to the pre-fix code).
   c. Conditional git proof: IF Task 1.2's fix was already committed,
      `git diff HEAD -- crates/camel-cli/tests/compiled_artifact_test.rs`
      must be EMPTY.
4. Load repetition with PROVEN co-load overlap (active compiler work
   inside the NAMED TEST's execution window):
   - Fresh logs first: `rm -f /home/shared/tmp/compiled-artifact-drain-flake/evidence/coload-timeline.log /home/shared/tmp/compiled-artifact-drain-flake/evidence/load20.log` (stale intervals must not count).
   - Create the throwaway co-load crate OUTSIDE the repo
     (`/home/shared/tmp/compiled-artifact-drain-flake/coload-crate/`,
     standalone, no workspace deps): `Cargo.toml` with
     `[package] name = "coload-marker-762" version = "0.1.0" edition = "2021"`,
     and a `loop.sh` script (see below). The crate's `src/lib.rs` is
     REGENERATED with fresh, VALID Rust content each iteration (the
     iteration number is embedded as `u32` LITERALS so every function
     type-checks; `#![allow(dead_code)]` on top) — fresh content forces
     a real recompile per iteration WITHOUT touching any shared source,
     so the measured test-side target NEVER rebuilds.
     `loop.sh` (written by the parent BEFORE launch, so no nested-quote
     heredoc runs inside `setsid`):
     ```bash
     #!/usr/bin/env bash
     STOP=/home/shared/tmp/compiled-artifact-drain-flake/evidence/coload.stop
     CRATE=/home/shared/tmp/compiled-artifact-drain-flake/coload-crate
     TL=/home/shared/tmp/compiled-artifact-drain-flake/evidence/coload-timeline.log
     trap 'pkill -P $$ 2>/dev/null' TERM INT EXIT
     j=0
     until [ -f "$STOP" ]; do
       j=$((j+1))
       python3 - "$j" > "$CRATE/src/lib.rs" <<'PYEOF'
     import sys
     j = int(sys.argv[1])
     fns = "\n".join(
         f"    pub fn f{i}() -> u32 {{ {i}u32.wrapping_mul({j}u32).wrapping_add(({i}u32) ^ ({j}u32)) }}"
         for i in range(200)
     )
     print("#![allow(dead_code)]")
     print(f"pub fn gen{j}() -> u32 {{ {j}u32 }}")
     print(fns)
     PYEOF
       echo "coload $j start $(date +%s.%N)" >> "$TL"
       if CARGO_TARGET_DIR=/home/shared/tmp/compiled-artifact-drain-flake/target-coload cargo check --manifest-path "$CRATE/Cargo.toml" >> "$TL" 2>&1; then
         echo "coload $j end-ok $(date +%s.%N)" >> "$TL"
       else
         echo "coload $j end-fail $(date +%s.%N)" >> "$TL"
       fi
     done
     echo coload-loop-done >> "$TL"
     ```
   - Launch the co-load in its own session: `setsid bash /home/shared/tmp/compiled-artifact-drain-flake/coload-crate/loop.sh &`
     (non-job-control safe PGID discovery — with job control enabled
     `setsid` forks and `$!` is NOT the PGID):
     `sleep 1; COLPID=$(pgrep -f "coload-crate/loop.sh" | head -1); COLPGID=$(ps -o pgid= -p "$COLPID" | tr -d " ")`.
     The leader carries the trap that reaps its children on TERM.
     Only `end-ok` intervals count as successful compile intervals; the
     until-loop keeps compiler work LIVE for the whole measured window
     (stopped only by the ABSOLUTE-path stopfile the workers watch).
   - Warm the measured side BEFORE the loop so no pass compiles:
     `cargo test -p camel-cli --test compiled_artifact_test --no-run`
     (with `CARGO_TARGET_DIR=/home/shared/tmp/compiled-artifact-drain-flake/target`).
   - Start 32 spinner subshells in a SECOND session the same way
     (marker string `spinner-marker-762` in the command line; busy-loop
     until the same ABSOLUTE stopfile; discover SPINPGID via pgrep on
     the marker + `ps -o pgid=`).
   - Activity sampler (third session): every 2 s append
     `sample <ts> coload-rustc=<N> testbin=<0|1>` to
     `coload-timeline.log`, where N = count of `rustc` processes in
     COLPGID (`ps -eo pgid,comm | awk -v g=$COLPGID '$1==g && $2=="rustc"' | wc -l`
     — NOTE the column order: pgid is field 1, comm field 2) and
     testbin = 1 when the named test binary is running
     (`pgrep -f "deps/compiled_artifact_test"` non-empty), until the
     stopfile exists.
   - Run the measured loop (per pass: the exact command, named interval,
     exit status, wall time via PATH-resolved `command time` —
     `/usr/bin/time` is NOT present on this host):
     `for i in $(seq 1 20); do echo "pass $i command: cargo test -p camel-cli --test compiled_artifact_test route_server_drains_inflight_request" >> /home/shared/tmp/compiled-artifact-drain-flake/evidence/load20.log; echo "pass $i start $(date +%s.%N)" >> /home/shared/tmp/compiled-artifact-drain-flake/evidence/load20.log; command time -f "pass $i wall %e s" cargo test -p camel-cli --test compiled_artifact_test route_server_drains_inflight_request >> /home/shared/tmp/compiled-artifact-drain-flake/evidence/load20.log 2>&1; echo "pass $i exit $?" >> /home/shared/tmp/compiled-artifact-drain-flake/evidence/load20.log; echo "pass $i end $(date +%s.%N)" >> /home/shared/tmp/compiled-artifact-drain-flake/evidence/load20.log; done`
     (the warm-up from above means each pass invocation is essentially
     the test run itself).
   - Cleanup, group-scoped + trap-reaped (detached `setsid` leaders are
     NOT children — do not `wait` on them; poll instead):
     `touch /home/shared/tmp/compiled-artifact-drain-flake/evidence/coload.stop`
     (ABSOLUTE path — the workers watch the absolute path);
     `kill -- -COLPGID`; `kill -- -SPINPGID`; then poll up to 10 s for
     the leaders to vanish (`kill -0 $COLPID` fails), then verify:
     `ps -eo pid,pgid | awk -v g=$COLPGID '$2==g'` EMPTY, same for
     SPINPGID, `pgrep -f "coload-crate"` EMPTY, `pgrep -f "spinner-marker-762"`
     EMPTY. Remove the stopfile afterwards.
   - Overlap analysis: count the passes whose `[pass start, pass end]`
     interval contains at least one sampler line with
     `coload-rustc >= 1` AND `testbin=1` (active compiler work while
     the NAMED TEST binary was executing — cargo startup alone does not
     count). EXPECTED >= 10 such passes.
   - EXPECTED overall: 20 passes each with `test result: ok` and
     `exit 0`.
5. Full-binary evidence (blessed acceptance): run the WHOLE
   `compiled_artifact_test` binary once with no filter —
   `cargo test -p camel-cli --test compiled_artifact_test` — record the
   exit status and the MULTI-test summaries (the binary's full result
   line(s); the one-test rule does NOT apply here). EXPECTED: `test
   result: ok` for the binary. Save to
   `/home/shared/tmp/compiled-artifact-drain-flake/evidence/full-binary.log`.
6. camel-cli lane row (ruling Q2 gate): run the AGENTS.md lane command
   once — `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --no-fail-fast`
   — record the exit status and the multi-test summaries. EXPECTED:
   exit 0. Save to
   `/home/shared/tmp/compiled-artifact-drain-flake/evidence/lane-row.log`.
7. Conductor STAGE 4 gates (recorded in the park gate table, not run in
   this task): `bash scripts/gates-local.sh` exit 0 (transient unit,
   polled in-turn) and `openspec validate compiled-artifact-drain-flake --type change --json`.
8. Final integrity: `cmp` against the snapshot exit 0; the three
   assertion-byte diffs from step 3b all EMPTY; the conditional
   `git diff HEAD -- crates/camel-cli/tests/compiled_artifact_test.rs`
   EMPTY when 1.2 was committed; no `#[ignore]`, no retry loops, no
   `TEMP EVIDENCE`, `allow-test-sleep` absent from the drain flow; all
   co-load groups verified dead and the stopfile removed.

**Tests:**
- name: `route_server_drains_inflight_request` (existing #[test])
- setup: fixed flow (snapshot-verified); hooks per step; step 4 under 32 spinners + a live fresh-content compile loop (separate target, throwaway crate)
- action: single-test runs with hooks (P1-new, P2-new), then 20 looped runs under proven co-load
- assert: hook runs and measured passes carry command + exit status + exactly one `test result:` naming one executed test; P1-new and P2-new pass; 20/20 load passes pass; >= 10 passes contain a sampler line with `coload-rustc >= 1` AND `testbin=1` inside their interval
- command: `cargo test -p camel-cli --test compiled_artifact_test route_server_drains_inflight_request`
- expected: pass everywhere; hooks removed afterwards (snapshot `cmp` 0)

**Acceptance:**
- All five logs exist under `/home/shared/tmp/compiled-artifact-drain-flake/evidence/` and are NON-VACUOUS: hook runs and each measured pass record the exact command, exit status, and exactly one `test result:` naming ONE executed test; `full-binary.log` and `lane-row.log` record exit status + their own MULTI-test summaries (a build error or 0-test run anywhere is a HARNESS failure — fix and rerun, never evidence)
- `p1-new.log` and `p2-new.log`: `test result: ok`, exit 0; `load20.log`: 20 x `pass $i exit 0` + 20 x `test result: ok`, zero failures
- `coload-timeline.log` + `load20.log`: >= 10 passes whose interval contains a sampler line with `coload-rustc >= 1` AND `testbin=1`; all co-load process groups verified empty after cleanup; stopfile removed
- worst FULL-INVOCATION wall time documented separately from the route's 25 s (drain) and 60 s (gate) clocks
- `cmp` exit 0; the three assertion-byte diffs EMPTY; the conditional `git diff HEAD -- <test file>` (when 1.2 is committed) EMPTY; no `#[ignore]`/retry/`TEMP EVIDENCE`; `grep -c "TEMP EVIDENCE"` == 0

- [x] 1.3
