# Tasks: watch-macos-startup-pass

Single phase. All code changes test-only in the `#[cfg(test)]` module of
`crates/camel-core/src/hot_reload/adapters/reload_watcher.rs`. Production
code is untouched. Evidence record lives OUTSIDE the hashed change dir:
`proof-watch-macos-startup-pass.md` at the WORKTREE ROOT (committed; linked
from bd rc-dt6wl). Environment for every cargo step:
`CARGO_TARGET_DIR=/home/shared/tmp/watch-macos-startup-pass/target`,
`TMPDIR=/home/shared/tmp`, repo root = worktree
`/home/shared/rust-camel-worktrees/watch-macos-startup-pass`.

## camel-core (hot_reload idle-seam tests)

### Task 1.1: Commits-witnessed warm-up-fence rework of the two idle-seam tests

**Files:**
- `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs` (modified — `#[cfg(test)]` module only)

**Steps:**
0. Pristine baseline record: with the file still unmodified
   (`git -C /home/shared/rust-camel-worktrees/watch-macos-startup-pass
   status --short` shows no rust diff), run once
   `CARGO_TARGET_DIR=/home/shared/tmp/watch-macos-startup-pass/target TMPDIR=/home/shared/tmp cargo test -p camel-core --lib hot_reload::adapters::reload_watcher`
   from the worktree; record the test count and the green result in
   `proof-watch-macos-startup-pass.md` — this is the before-count every
   later run is compared against.
1. Witness plumbing (test-owned channel, set up BEFORE the closure is
   built): create `let (witness_tx, mut witness_rx) = tokio::sync::watch::
   channel((0u64, 0u64));` at the top of
   `one_edit_runs_exactly_one_pass_over_65_folders`; derive
   `let edit_idle_rx = witness_rx.clone();` (moved into the `discover`
   closure) and `let commit_rx = witness_rx.clone();` plus
   `let warmup_seq_cell = Arc::new(AtomicU64::new(0));`. Extend
   `FakeReloadTarget` with an optional witness field
   `commit_witness: Option<(Arc<AtomicU64>, Mutex<tokio::sync::watch::
   Receiver<(u64, u64)>>)>` (default `None` in `new`, so all existing
   tests are untouched) and a setter `set_commit_witness(&self, cell:
   Arc<AtomicU64>, rx: watch::Receiver<(u64, u64)>)` storing
   `(cell, Mutex::new(rx))` — the `Mutex` keeps `FakeReloadTarget` `Sync`
   (`watch::Receiver` alone is not). In `commit()`, BEFORE the payload is
   published (and before `self.commits.fetch_add(1, Ordering::SeqCst)`),
   when the witness is present, store `witness.1.lock().expect("commit
   witness poisoned").borrow().0` into `witness.0` with `Ordering::SeqCst`
   — the capture happens inside the loop epoch, before any ack can fire, and
   storing before publishing the payload guarantees that observing a payload
   in the gate means the cell already holds the committing epoch's sequence.
   Call
   `target.set_commit_witness(Arc::clone(&warmup_seq_cell), commit_rx);`
   before registration. Replace the scaffold call with a variant
   `spawn_idle_watch_watcher_with_idle_tx(watch_dirs, discover,
   dev_provider, publish, witness_tx)` — a copy of
   `spawn_idle_watch_watcher` (:4885) that takes
   `idle_tx: watch::Sender<(u64, u64)>` and forwards `Some(idle_tx)` to
   `watch_and_reload_with_barriers_and_factory` (which already accepts
   `idle_tx: Option<Sender>`), returning `(CancellationToken,
   JoinHandle<..>)` without creating or returning its own receiver; the
   test uses its own `witness_rx` (renamed `idle_rx` locally if clearer)
   for every gate. Keep the existing `spawn_idle_watch_watcher` untouched
   for all other tests. In the `discover` closure, after the existing
   per-file reads, check the CONTENT of `route_files[7]` and when it
   contains `edited: true` set `edited_seen: Arc<AtomicBool>` and record
   `edited_marker_seq: Arc<AtomicU64>` = `edit_idle_rx.borrow().0` (both
   captured inside the serialized pass at marker-observation time;
   `AtomicBool`/`AtomicU64` are already imported in the test module).
2. Rework the fence in the same test: replace the block from the first
   `wait_for_condition(|| idle_rx.borrow().0 >= 1, ...)` up through the two
   absolute asserts (`assert_eq!(pass_baseline, 0, ...)`,
   `assert_eq!(discovery_baseline, 0, ...)`) with:
   (a) wait first ack: `wait_for_condition(|| idle_rx.borrow().0 >= 1,
   Duration::from_secs(5))`; read `idle_seq_after_first_ack =
   idle_rx.borrow().0` and `commits_pre_warmup =
   target.commits.load(Ordering::SeqCst)`;
   (b) warm-up edit (DevTarget, payload-consistency witness): bind
   `warmup_body = "hello {{ 1 + 1 }}\n".repeat(4)` and
   `fs::write(&tracked_path, &warmup_body)` — a `DevTarget`-classified batch
   runs NO full pass (:1033-1040), so pass/discovery counters are undisturbed
   by the warm-up;
   (c) witness gate (payload consistency): replace the commits-counter gate
   with
   ```rust
   wait_for_condition(
       || {
           target
               .commit_payloads
               .lock()
               .expect("commit payload log poisoned")
               .iter()
               .skip(commits_pre_warmup)
               .any(|payload| payload == warmup_body.as_bytes())
       },
       Duration::from_secs(5),
   )
   .await;
   ```
   — only a post-snapshot commit whose captured payload equals the complete
   warm-up body qualifies; `commit()` stores the pre-ack epoch sequence into
   `warmup_seq_cell` before the payload is published (and before the `commits`
   increment), so observing a payload guarantees the cell already holds the
   committing epoch's sequence; there is NO observation-time sequence read;
   (d) drained gate (bounded strict-sequence `wait_for`, handling BOTH
   failure modes distinctly):
   ```
   match tokio::time::timeout(
       Duration::from_secs(5),
       idle_rx.wait_for(|(s, _)| *s > warmup_seq_cell.load()),
   ).await {
       Ok(Ok(_)) => {}
       Ok(Err(_)) => panic!("idle channel closed before the warm-up drain ack"),
       Err(_) => panic!("no ack newer than the witnessed warm-up epoch within 5s"),
   }
   ```
   `watch::wait_for` re-evaluates the CURRENT value first, so the gate
   completes even when the qualifying ack fired before the test resumed.
   An unrelated batch that committed before the witness has its ack at
   `seq <= warmup_seq_cell`, so the predicate stays false for it; the
   fence opens only on an ack published after the witnessed epoch;
   (e) read `(idle_baseline, watermark_baseline) = *idle_rx.borrow()`,
   `pass_baseline`, `discovery_baseline` — no absolute-zero assertion;
   (f) 2 s quiet window: `tokio::time::sleep(Duration::from_secs(2))`
   annotated `// allow-test-sleep: measurement window`, then four
   `assert_eq!` stability checks (`idle_rx.borrow().0 == idle_baseline`,
   `.1 == watermark_baseline`, pass, discovery) — each assert message
   NAMES the counter that moved ("idle seq advanced in the post-drain
   window", "watermark advanced in the post-drain window", "pass count
   moved in the post-drain window", "discovery count moved in the
   post-drain window") so a CI failure locates the phase.
3. Keep the remainder of the test (edit of `route_files[7]`, post-edit
   waits, exact-once asserts, 500 ms window) but: (i) the post-edit wait
   becomes `wait_for_condition(|| pass_count.load(..) > pass_baseline &&
   edited_seen.load(..), Duration::from_secs(5))`; (ii) add the edit's
   strictly-newer-ack drain immediately after it —
   `tokio::time::timeout(Duration::from_secs(5), idle_rx.wait_for(
   |(seq, _)| *seq > edited_marker_seq.load())).await` with the same
   distinct closed/timeout panic messages (attribution ordering for the
   edit's epoch); (iii) the post-edit idle-seq assert changes from
   `== idle_baseline + 1` to `>= idle_baseline + 1`; the watermark-advance
   assert stays `>` (the edit epoch is a normal queued CRMR batch; a
   rescan-coalesced edit bypassing the queue is the acknowledged residual,
   documented in the doc comment).
4. Add a doc comment on the test stating, as hypotheses (per design.md):
   notify 8.2.1 FSEvents (`sinceWhen = kFSEventStreamEventIdSinceNow`,
   `latency = 0.0`, `FileEvents | NoDefer`) may surface pre-registration
   seed writes at stream start — per-file Modify flush, `MustScanSubDirs` →
   `Flag::Rescan`, or 65-eligible-deliveries overflow of the 64-slot queue
   driving recovery; the wave is bounded but may run one or more passes, so
   baselines are taken behind a payload-consistency warm-up fence: the
   witness is a post-snapshot commit whose captured payload equals the
   complete warm-up body (`FakeReloadTarget::commit_payloads`, read from
   `tracked_path` inside `commit()`; pre-write commits cannot match;
   post-write recovery commits are the accepted recovery-coverage case).
   The seq cell is stored inside every commit before the payload is
   published (and before the `commits` increment), so observing a payload in
   the gate guarantees the cell already holds the committing epoch's sequence;
   the strict gate drains through the latest captured epoch (at-or-after the
   body-observing commit) by requiring a strictly newer idle ack — watermark-free because rescan notices bypass the queue. The
   drain covers prior queued/debouncing/recovery work, not future OS
   delivery; a later warm-up delivery moving only idle seq + watermark is
   the documented after-fence residual.
5. Rework `over_64_folders_settles_zero_passes_in_quiet_window` (NO warm-up,
   no witness plumbing — its contract is zero triggers): keep the first-ack
   `wait_for_condition(|| idle_rx.borrow().0 >= 1, ...)`, DELETE the two
   absolute asserts (`pass_count == 0`, `discovery_count == 0`), move the
   four baseline reads to AFTER the ack wait; keep the existing 2 s window
   and its four stability asserts unchanged. Keep the name; extend the doc
   comment by one line: an FSEvents startup wave may legitimately move
   counters before the drained ack, so the contract is no movement across
   the post-drain window.
6. Run `cargo fmt --check --all` and
   `cargo clippy -p camel-core --all-targets -- -D warnings` (env above);
   fix any issue in the touched test code only.

**Tests:**
- `one_edit_runs_exactly_one_pass_over_65_folders` (modified): setup =
  temp root with 65 seeded `dNN/route.yaml`, registered `FakeReloadTarget`
  (owned `Arc` retained, commit witness set via `set_commit_witness`),
  real notify watcher with idle seam via the test-owned channel +
  `spawn_idle_watch_watcher_with_idle_tx`; action = wait first ack, warm-up
  write of `tracked.jinja`, commits witness gate, strictly-newer-ack drain,
  read baselines, observe 2 s quiet window, edit `route_files[7]`,
  witnessed wait + edit-epoch drain, observe 500 ms; assert = counters
  unchanged across the quiet window, `pass == pass_baseline + 1`,
  discovery delta `== 1`, `idle_seq_after >= idle_baseline + 1`,
  `watermark_after > watermark_baseline`; command =
  `cargo test -p camel-core --lib hot_reload::adapters::reload_watcher::tests::one_edit_runs_exactly_one_pass_over_65_folders`
  (env above); expected = green on the pristine tree (step-0 record) and
  green after the rework — the rework changes no test names or count.
- `over_64_folders_settles_zero_passes_in_quiet_window` (modified): setup =
  same scaffold without any edit; action = wait first ack, read baselines,
  observe the existing 2 s window; assert = idle seq, watermark, pass,
  discovery all unchanged across the window; command =
  `cargo test -p camel-core --lib hot_reload::adapters::reload_watcher::tests::over_64_folders_settles_zero_passes_in_quiet_window`;
  expected = green before (step-0 record) and after.

**Acceptance:**
- The step-0 pristine record exists (test count + green) and both tests pass
  3 consecutive runs each after the rework (command above, env above).
- `cargo fmt --check --all` exit 0;
  `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0.
- No production (`non-test`) code changed: `git diff` touches only
  `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs` with no
  change outside `#[cfg(test)]` regions (verifiable by the diff content:
  only `mod tests` items).

- [x] 1.1

### Task 1.2: Temporary real-event proofs (reverted before commit)

**Files:**
- `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs` (modified temporarily — `#[cfg(test)]` only; reverted)
- `proof-watch-macos-startup-pass.md` (modified — probe evidence appended; worktree root)

**Steps:**
1. Late-delivery proof: in `one_edit_runs_exactly_one_pass_over_65_folders`,
   immediately after the baseline reads (Task 1.1 step 2(e)), insert
   `fs::write(&route_files[1], "routes: []\nlate: true").expect("late
   delivery probe write");` — run the test (env above) and record that the
   2 s quiet-window stability assert FAILS (post-fence movement is caught);
   remove the line, re-run, record green.
2. Sustained-movement proof: in the same test, capture
   `let probe_target = route_files[2].clone();` BEFORE the
   `spawn_idle_watch_watcher_with_idle_tx(vec![root], ...)` call (`root`
   is moved into the call, so the probe must capture the file path, not
   the root), and after the baselines insert `let _probe =
   tokio::spawn(async move { for _ in 0..25 {
   tokio::time::sleep(Duration::from_millis(100)).await;
   // allow-test-sleep: temporary loop-detector proof, reverted before
   commit fs::write(&probe_target, "routes: []\nprobe:
   true").expect("sustained probe write"); } });` — run and record that
   the window stability assert FAILS (the 823 loop signature through the
   real classify→batch→pass pipeline); remove both fragments, re-run,
   record green.
3. Delayed-observer proof (A1 capture ordering): temporarily extend the
   fence in `one_edit_runs_exactly_one_pass_over_65_folders` — after the
   witness gate (Task 1.1 step 2(c)) and BEFORE the drained gate, insert
   `wait_for_condition(|| idle_rx.borrow().0 >
   warmup_seq_cell.load(Ordering::SeqCst), Duration::from_secs(5)).await;`
   — simulating an observer delayed until after the qualifying ack has
   already fired — then run the drained gate as specified. Run the test:
   record that the drained gate COMPLETES (watch::wait_for re-evaluates
   the current value; the qualifying ack N+1 was published while the
   observer was delayed). Remove the inserted wait, re-run, record green.
4. Append the three probe outcomes to `proof-watch-macos-startup-pass.md`
   with the evidence contract: late-delivery and sustained-movement probes
   = expected FAILURE of the window stability assert, then green after
   revert; delayed-observer probe = expected COMPLETION of the drained
   gate (green), then green after revert.
5. Verify cleanliness: `git diff` shows only the Task-1.1 rework (no probe
   remnants); re-run the two test commands once each, green.

**Tests:**
- late-delivery probe: setup = post-Task-1.1 worktree with the one-line
  probe; action = run the one_edit test command; assert = the quiet-window
  stability assert fails while the probe line exists; expected = FAIL, then
  PASS after revert.
- sustained-movement probe: setup = reworked test + cloned-path write task;
  action = run the one_edit test command; assert = the quiet-window
  stability assert fails while the write task exists; expected = FAIL, then
  PASS after revert.
- delayed-observer probe: setup = reworked fence with the inserted
  post-witness wait; action = run the one_edit test command; assert = the
  drained gate completes despite the observer being delayed past the
  qualifying ack; expected = COMPLETE (green), then green after revert.

**Acceptance:**
- Late-delivery and sustained-movement probes recorded with
  FAIL-as-expected and green-after-revert evidence; delayed-observer probe
  recorded with drained-gate-completes evidence and green-after-revert.
- `git diff` contains no probe remnants; the two test commands pass once
  each after revert.
- `cargo fmt --check --all` exit 0 and
  `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0 after
  the revert.

- [x] 1.2

### Task 1.3: Targeted proof sweep (5x filter + camel-core lanes)

**Files:**
- `proof-watch-macos-startup-pass.md` (modified — append results; worktree root, OUTSIDE the change dir)

**Steps:**
1. Run 5 consecutive times:
   `CARGO_TARGET_DIR=/home/shared/tmp/watch-macos-startup-pass/target TMPDIR=/home/shared/tmp cargo test -p camel-core --lib hot_reload::adapters::reload_watcher`
   from the worktree; record per-run pass/fail counts and the test count;
   compare against the step-0 before-count from Task 1.1 (must be equal —
   the rework adds/removes no tests).
2. Run the camel-core lanes (env above):
   `cargo test -p camel-core --test hot_reload`,
   `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`,
   `cargo test -p camel-core --lib --features test-support`.
3. Run `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering`
   (env above) — camel-core lane row per AGENTS.md.
4. Append to `proof-watch-macos-startup-pass.md`: the probe verdict
   one-paragraph summary (hypotheses H1/H2/H3 + commits-witnessed fence),
   the step-0 before-count, the 5x per-run table (counts + zero failures),
   and each lane command + exit code + test-count line.

**Tests:**
- `hot_reload::adapters::reload_watcher` filter x5: setup = post-Task-1.2
  worktree; action = run the filter command 5 times consecutively; assert =
  0 failures in every run, test count equal to the step-0 before-count
  across runs (no flake); command as in step 1; expected = pass 5/5.
- `camel-core --test hot_reload`: setup = post-Task-1.2 worktree; action =
  run; assert = exit 0, 0 failures; expected = pass.
- `camel-core --test hexagonal_architecture_boundaries_test`: action = run;
  assert = exit 0; expected = pass.
- `camel-core --lib --features test-support`: action = run; assert = exit 0;
  expected = pass.
- `camel-test --features integration-sql --test sql_deadline_ordering`:
  action = run; assert = exit 0; expected = pass.

**Acceptance:**
- All listed commands exit 0 with counts recorded in
  `proof-watch-macos-startup-pass.md`.
- The proof file contains the 5x run table with zero failures and the
  before-count equality check.
- No source file outside `crates/camel-core/src/hot_reload/adapters/
  reload_watcher.rs`, `proof-watch-macos-startup-pass.md`, and
  `openspec/changes/watch-macos-startup-pass/**` is modified
  (`git status --short` clean of anything else).

- [x] 1.3

### Task 1.4: Workspace sweep and evidence record

**Files:**
- `proof-watch-macos-startup-pass.md` (modified — append workspace results; worktree root)

**Steps:**
1. Run `cargo build --workspace` (env above) from the worktree; record exit
   code and duration.
2. Run `cargo test --workspace --lib` (env above); record exit code, total
   test count, failures.
3. IF (and only if) step 2 fails on an unrelated pre-existing breakage:
   verify the failure exists on `main` by RUNNING the same command on a
   clean main checkout. `main` is already checked out at
   `/home/kenny/dev/rust-camel`, so the verification worktree MUST be
   detached: record `MAIN_SHA=$(git -C /home/kenny/dev/rust-camel
   rev-parse main)`, then `git -C /home/kenny/dev/rust-camel worktree add
   --detach /home/shared/rust-camel-worktrees/watch-macos-startup-pass-maincheck
   "$MAIN_SHA"`; run the identical failing command there with
   `CARGO_TARGET_DIR=/home/shared/tmp/watch-macos-startup-pass/target-maincheck TMPDIR=/home/shared/tmp`;
   record the MAIN_SHA and the output verbatim in the proof file; a
   timeout or an inconclusive run is recorded as INCOMPLETE — never as a
   pre-existing-failure exemption; then
   `git -C /home/kenny/dev/rust-camel worktree remove --force
   /home/shared/rust-camel-worktrees/watch-macos-startup-pass-maincheck`.
   The conductor alone decides exemption per the AGENTS.md procedure (bd
   follow-up + report note).
4. Append the workspace results to
   `proof-watch-macos-startup-pass.md` with a short "macOS CI verification"
   section stating what CI must verify (design.md §macOS verification):
   macos-latest `cargo test -p camel-core --lib` green including both
   idle-seam tests on the next macOS Build + Smoke run. Add the final
   "Blessing & hashes" section: the plan-bless hash string.

**Tests:**
- `cargo build --workspace`: setup = post-Task-1.3 worktree; action = run;
  assert = exit 0; expected = pass.
- `cargo test --workspace --lib`: setup = post-Task-1.3 worktree; action =
  run; assert = exit 0 with 0 failures (or an INCOMPLETE/main-verified
  record per step 3 — never a silent skip); expected = pass.

**Acceptance:**
- Both workspace commands recorded with exit codes; the proof file complete
  (verdict paragraph, probe outcomes, 5x table, lanes, workspace, CI note,
  hash section).
- `git status --short` shows only the three allowed paths.
- No main-checkout build occurred (the main verification, if needed, ran in
  the detached `-maincheck` worktree at a recorded SHA, removed afterwards).

- [x] 1.4
