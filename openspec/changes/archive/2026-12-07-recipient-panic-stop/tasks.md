# Tasks: recipient-panic-stop

Single-phase change (no `## Phase N` grouping; design.md has no `## Phases`
section). All work is in `camel-processor` plus its docs surface. Tests are
the work: Task 1.1 lands the deterministic tests against the UNFIXED code and
captures the before-behaviour verbatim; Task 1.2 applies the fix and flips
the regression tests; Task 1.3 documents the approved breaking behaviour
change; Task 1.4 runs the quality gates.

## camel-processor

### Task 1.1: Add the six deterministic panic/stop tests + DropBomb fixture (pre-fix, expect behavioural failures)

**Files:**
- `crates/camel-processor/src/recipient_list.rs` (modified — only the
  `#[cfg(test)] mod tests` block; no production code changes in this task)

**Steps:**
1. Add a `DropBomb` test fixture at the top of `mod tests`:
   `struct DropBomb { detonated: Arc<AtomicBool> }` with a constructor
   `fn armed(detonated: Arc<AtomicBool>) -> Self`. Implement `Drop`: store
   `true` into `detonated` FIRST, then `panic!("drop bomb detonated")` — but
   only when `!std::thread::panicking()` (a `Drop` panic during unwind is a
   double panic and aborts the process; the guard keeps every detonation a
   first panic, containable at the task boundary).
2. Add test `parallel_stop_on_exception_panicking_recipient_aborts_the_rest`
   (the regression). `#[tokio::test(flavor = "multi_thread")]`. Arrange:
   resolver with three distinct URIs — `mock:slow` (body: send `()` on a
   `started_slow` oneshot the test awaits, then await a `release_rx` oneshot
   whose sender (`release_tx`) is stashed in
   `Arc<Mutex<Option<tokio::sync::oneshot::Sender<()>>>>` captured by the
   resolver and taken-and-sent by `mock:probe`'s body (mirror of the
   existing `Arc<Mutex<Option<Receiver>>>` pattern at
   `recipient_list.rs:800-822` — the TEST never sends the release); the
   body also holds a future-local `DropGuard` (same placement discipline as
   `DropBomb`: a local of the returned future, never endpoint state) whose
   `Drop` stores `true` into `dropped_incomplete: Arc<AtomicBool>` when
   `completed` is still `false`; finally the body sets
   `completed: Arc<AtomicBool>` to true and returns `Ok(ex)`),
   `mock:panic` (body: `let _ = fire_rx.await; panic!("recipient panicked")`
   — `fire_rx` is a oneshot the TEST holds as `fire_tx`; the panic is
   GATED on the test, because on a multi_thread runtime an un-gated panic
   can be polled and observed before `mock:slow` is ever polled — tokio
   1.54.1 LIFO slot ordering — which would make the fixed coordinator
   `abort_all()` before `started_slow` is sent and time the test out),
   `mock:probe` (body: take `release_tx` from the shared slot and send it,
   return `Ok(ex)`). Config: expression
   `"mock:slow,mock:panic,mock:probe"`,
   `.parallel(true)`, `.parallel_limit(2)`, `.stop_on_exception(true)`.
   Act: `tokio::spawn` the `svc.ready().await.unwrap().call(ex)` future;
   await `started_slow` wrapped in a 2s timeout and `.expect` it
   (deterministic now: nothing can abort `mock:slow` before the test fires
   the panic); `fire_tx.send(())`; await the call result wrapped in
   `tokio::time::timeout(Duration::from_secs(5), ..)`.
   Assert: result is
   `Err(CamelError::ProcessorError(msg))` with
   `msg.contains("recipient task panicked")`, AND `completed.load(..) ==
   false` — one `assert!` printing the actual result and the completed flag
   (this is what documents the before-behaviour when it fails on main:
   `Ok` + `completed == true`). Then await `dropped_incomplete == true`
   with a 2s poll loop (`tokio::time::timeout` around
   `loop { if flag.load(..) { break } tokio::task::yield_now().await }`) —
   the drop-guard probe proves `mock:slow` was dropped incomplete by the
   abort, not merely unfinished. On main the first assertion fails before
   the probe await, so the before-evidence is unchanged.
3. Add test `parallel_panic_and_error_race_first_failure_wins`. Arrange:
   `mock:slow-panic` (body: send `started` oneshot, then await a release
   oneshot the test NEVER sends — it would `panic!("late panic")` after it),
   `mock:err` (body: await that same `started` oneshot first, THEN return
   `Err(CamelError::ProcessorError("boom".to_string()))` — gating the
   primary error on the other task's start makes the ordering deterministic
   by construction), expression `"mock:err,mock:slow-panic"`,
   `.parallel(true)`, `.stop_on_exception(true)`.
   Act: spawn the call and await the result with a 5s timeout.
   Assert: the error message
   is exactly `"boom"` — the first failure observed (the primary failure) is
   returned; the aborted slow-panic task is never reported as a panic.
4. Add test `parallel_stop_on_exception_false_panicking_recipient_others_complete`.
   Arrange: `mock:panic` (immediate panic), `mock:slow-ok` (body: await a
   release oneshot, set `completed` to true, return `Ok(ex)` with body
   `"ok-body"`), expression `"mock:panic,mock:slow-ok"`, `.parallel(true)`,
   `.stop_on_exception(false)` (the default — state it explicitly).
   Act: spawn the call, yield ~10 times, send the release, await the result
   with a 5s timeout. Assert: result is `Ok` and the body aggregates the
   successful recipient (`"ok-body"` via `LastWins`), AND
   `completed.load(..) == true` (the remaining recipient completed —
   unchanged path).
5. Add test `parallel_panicking_endpoint_drop_does_not_escape_and_does_not_launder_ok`.
   Arrange: `mock:bomb-ok` — processor whose body ARMS the bomb as a local
   of the returned future (`let bomb = DropBomb::armed(flag.clone());`
   then `Box::pin(async move { let _keep = bomb; Ok(ex) })`) — arming MUST
   be inside the running future, never on the endpoint instance, because the
   endpoint pipeline cache clones the endpoint on insert
   (`crates/camel-processor/src/endpoint_pipeline.rs:69`) and a
   Drop-armed endpoint would let the cached clone detonate outside the task
   at service drop; paired with `mock:ok` (plain `Ok(ex)`), expression
   `"mock:bomb-ok,mock:ok"`, `.parallel(true)`, `.stop_on_exception(true)`.
   Act: await the call with a 5s timeout, then await the detonated flag
   (poll `tokio::time::timeout(Duration::from_secs(2), async { loop { if
   flag.load(..) { break } tokio::task::yield_now().await } })`).
   Assert: result is `Err` with a message containing
   `"recipient task panicked"` (whichever task `join_next` observes first —
   the bomb task's future locals drop before its output publishes, so the
   outcome is deterministic), AND the flag is `true` (containment actually
   exercised, not skipped).
6. Add test `parallel_aborted_panicking_drop_does_not_abort_the_process`.
   Arrange: `mock:bomb-slow` — processor whose body sends `started_bomb` on
   a oneshot, then ARMS a `DropBomb` as a local of the returned future
   (`let bomb = DropBomb::armed(flag_bomb.clone());` evaluated in the body
   before `Box::pin`, so the armed bomb exists only inside the running
   task, never on the endpoint instance — the endpoint pipeline cache
   clones the endpoint on insert,
   `crates/camel-processor/src/endpoint_pipeline.rs:69`), then awaits a
   release oneshot never sent; the bomb's `Drop` sets `detonated` BEFORE
   panicking and only when `!std::thread::panicking()` (a first panic,
   containable at the task boundary; a `Drop` panic during unwind is a
   double panic and aborts the process); the endpoint `Drop` itself is
   harmless.
   `mock:err` — body: await `started_bomb` first, THEN return
   `Err(CamelError::ProcessorError("boom".to_string()))` (the primary error
   is gated on the bomb actually running, not pre-start). Expression
   `"mock:bomb-slow,mock:err"`, `.parallel(true)`, `.stop_on_exception(true)`.
   Act: await the call with a 5s timeout, then await the detonated flag with
   a 2s poll loop (`tokio::time::timeout` around
   `loop { if flag_bomb.load(..) { break } tokio::task::yield_now().await }`).
   Assert: error message is exactly `"boom"` (primary failure
   preserved), `detonated == true` (the abort dropped the future inside the
   task and the bomb detonated there — contained), and the test process did
   not abort (implicit: the assertions after the await ran).
7. Add test `parallel_success_results_follow_completion_order` (ordering
   pin). Arrange: `mock:a` returns `Ok(ex)` with body `"A"` immediately;
   `mock:b` returns `Ok(ex)` with body `"B"` immediately; expression
   `"mock:a,mock:b"`, `.parallel(true)`, `.parallel_limit(1)`,
   `.strategy(MulticastStrategy::CollectAll)`. With the limit of 1, `b` is
   not spawned until `join_next` has observed and pushed `a`'s result, so
   the aggregation order is deterministic by construction (under limit(1)
   completion order equals spawn order; the pin is the observable
   aggregation order — noted, not hidden). Act: await the call. Assert: the
   resulting body is
   `Value::Array([Value::String("A"), Value::String("B")])` in that order.
8. Run the new tests against the UNFIXED code and CAPTURE THE OUTPUT
   VERBATIM (this is the park's before-evidence). Export
   `CARGO_TARGET_DIR=/home/shared/tmp/recipient-panic-stop/target` and
   `TMPDIR=/tmp`, then run this single command from the worktree root and
   save full stdout+stderr to
   `/home/shared/tmp/recipient-panic-stop/before-tests.log`:
   `cargo test -p camel-processor --lib recipient_list::tests:: -- --nocapture`.
   Expected: exactly the two regression tests FAIL (assertion output shows
   the remaining recipient completing / `Ok` partial result), the other four
   PASS. Do NOT "fix" the failures in this task.

**Tests:** (see steps 2–7 for the full executable specs; all in
`crates/camel-processor/src/recipient_list.rs` `mod tests`)
- `parallel_stop_on_exception_panicking_recipient_aborts_the_rest` — FAILS
  on main (expected; before-behaviour: `Ok`, slow recipient completed).
- `parallel_panic_and_error_race_first_failure_wins` — passes on main (pin).
- `parallel_stop_on_exception_false_panicking_recipient_others_complete` —
  passes on main (pin).
- `parallel_panicking_endpoint_drop_does_not_escape_and_does_not_launder_ok` —
  FAILS on main (expected; laundering visible).
- `parallel_aborted_panicking_drop_does_not_abort_the_process` — passes on
  main (pin).
- `parallel_success_results_follow_completion_order` — passes on main (pin).
- command: `CARGO_TARGET_DIR=/home/shared/tmp/recipient-panic-stop/target TMPDIR=/tmp cargo test -p camel-processor --lib recipient_list::tests:: -- --nocapture`
- expected: exactly 2 failures / 4 passes OF THE SIX NEW TESTS (all 21
  pre-existing `recipient_list::tests::` tests also run under this filter
  and pass), full
  output captured to `/home/shared/tmp/recipient-panic-stop/before-tests.log`.

**Acceptance:**
- Export `CARGO_TARGET_DIR=/home/shared/tmp/recipient-panic-stop/target`
  and `TMPDIR=/tmp` for every cargo command in this task.
- `cargo test -p camel-processor --lib recipient_list::tests::` compiles and
  runs with exactly the expected 2 failures / 4 passes (behavioural, no
  hangs — every await is timeout-wrapped).
- Before-log exists at `/home/shared/tmp/recipient-panic-stop/before-tests.log`
  and its failure messages show the remaining recipients completing and the
  `Ok` partial results.
- `cargo fmt --check --all` exits 0 (with
  `CARGO_TARGET_DIR=/home/shared/tmp/recipient-panic-stop/target`).
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0
  (tests included).
- No production (non-test) code changed: `git diff -U0 --
  crates/camel-processor/src/recipient_list.rs | grep '^@@' | sed -E
  's/^@@ -[0-9]+(,[0-9]+)? \+([0-9]+).*/\2/' | awk '$1 < 225 { bad=1 } END
  { exit bad }'` exits 0 — every hunk starts at or after line 225 (the
  `#[cfg(test)]` marker is line 224).

- [x] 1.1

### Task 1.2: Map JoinError::is_panic into the stop_on_exception arm (the fix)

**Files:**
- `crates/camel-processor/src/recipient_list.rs` (modified — the parallel
  drain loop, lines ~97–129)

**Steps:**
1. Replace the panic arm of the `join_set.join_next()` match. Current:
   `Err(join_err) if join_err.is_panic() => { last_parallel_error = Some(...) }`.
   New: build the error first
   (`let err = CamelError::ProcessorError(format!("recipient task panicked: {join_err}")));`),
   then `if config.stop_on_exception { join_set.abort_all(); return Err(err); }`,
   else `last_parallel_error = Some(err);`. Keep the exact
   `"recipient task panicked: {join_err}"` classification wording. Add the
   comment block: OD-2 (bd rc-u1cak.2) — a panicking recipient is a failed
   recipient; under `stop_on_exception` it follows the same fail-fast path
   as an ordinary recipient error (abort the outstanding recipients, return
   the first failure observed — primary preserved); the zero-success guard
   below still covers `stop_on_exception=false` (ADR-0058).
2. Leave the `Ok(Err(e)) if config.stop_on_exception` arm, the
   `Ok(Err(e))` recording arm, and the `Err(_) => {}` cancellation arm
   byte-identical (the explicit catch-all cancellation arm after the
   `is_panic` guard is load-bearing: a task cancelled by `abort_all` is a
   non-panic `JoinError` and must never be reported as a panic).
3. Leave everything else byte-identical: the zero-success guard, the
   refill logic, the sequential arm, `aggregate_results`.
4. Re-run the new tests (same command as Task 1.1 step 8) and capture the
   after-output verbatim to
   `/home/shared/tmp/recipient-panic-stop/after-tests.log` — all six new
   tests plus the pre-existing suite must pass. Run the full crate suite:
   `cargo test -p camel-processor` (lib + doc tests).

**Tests:**
- all six new tests from Task 1.1 now PASS — command:
  `CARGO_TARGET_DIR=/home/shared/tmp/recipient-panic-stop/target TMPDIR=/tmp cargo test -p camel-processor --lib recipient_list::tests:: -- --nocapture`
- expected: 6/6 new tests pass; 0 failures in the whole lib suite; the
  regression test's pass proves the slow recipient was aborted
  (`completed == false`, `dropped_incomplete == true`) and the call
  returned the panic error.
- full crate lane: `CARGO_TARGET_DIR=/home/shared/tmp/recipient-panic-stop/target TMPDIR=/tmp cargo test -p camel-processor` — exit 0.

**Acceptance:**
- Export `CARGO_TARGET_DIR=/home/shared/tmp/recipient-panic-stop/target`
  and `TMPDIR=/tmp` for every cargo command in this task.
- All pre-existing tests pass UNCHANGED (no edits outside the panic arm;
  `git diff` between Task 1.1's commit and this one touches only the panic
  arm lines).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- `CARGO_TARGET_DIR=/home/shared/tmp/recipient-panic-stop/target cargo test -p camel-processor` exits 0.
- After-log at `/home/shared/tmp/recipient-panic-stop/after-tests.log` shows
  the six tests passing verbatim.

- [x] 1.2

### Task 1.3: Document the approved breaking behaviour change (docs + CONTEXT)

**Files:**
- `docs/src/yaml-dsl/step-verbs/routing.md` (modified — the `recipient_list`
  section ONLY; the `multicast`/`scatter_gather` `stop_on_exception` row is
  NOT touched)
- `docs/src/eip/recipient-list.md` (modified)
- `crates/camel-processor/CONTEXT.md` (modified — the `recipient_list` row
  of the segment table, line ~37)

**Steps:**
1. Load the `ste-writing` skill before touching any `.md` file. Apply its
   rules to every sentence written in this task.
2. `docs/src/yaml-dsl/step-verbs/routing.md`, `recipient_list` section
   (~line 103): change the `stop_on_exception` row description from
   `Stop on first error` to `Stop on first error or recipient panic`, and
   add one short breaking-change paragraph after the example YAML block, in
   the `docs/src/components/jms.md` style (old behaviour → new behaviour →
   migration): a panicking recipient used to let the remaining recipients
   finish and could return a partial success with `stop_on_exception=true`;
   it now fails the step at the panic with a `recipient task panicked`
   error. Routes that need the old behaviour set `stop_on_exception: false`.
   Keep it prose, no heading, 2–3 sentences.
3. `docs/src/eip/recipient-list.md`: extend the paragraph at line 33 (the
   one describing step-error boundary semantics) with the panic rule and
   the breaking note in the same style: under `stop_on_exception=true` a
   panicking parallel recipient is a failed recipient — it aborts the
   remaining recipients and fails the step; under `stop_on_exception=false`
   the panic is recorded as an ordinary failure and the others continue
   (zero successes still fails per ADR-0058). Cite the spec:
   `segment-outcome-composition` (Panicked parallel branch classification)
   and bd rc-u1cak.2.
4. `crates/camel-processor/CONTEXT.md` row 37 (`recipient_list`): append the
   panic policy to the row's description: parallel-mode recipient panic maps
   to a representative `ProcessorError` (`recipient task panicked`); under
   `stop_on_exception=true` it triggers early termination like an ordinary
   error (primary failure preserved; cancellation by `abort_all` never
   reported as panic); under `stop_on_exception=false` it participates in
   the representative-error/zero-success accounting (spec:
   segment-outcome-composition, bd rc-u1cak.2). Match the row style of the
   `SplitSegment` row (line 70) which carries the analogous note.
5. Build and test the docs (from the repo root of the worktree):
   `nix shell nixpkgs#mdbook -c mdbook build docs` and
   `nix shell nixpkgs#mdbook -c mdbook test docs` — both must exit 0.

**Tests:**
- `nix shell nixpkgs#mdbook -c mdbook build docs` → exit 0.
- `nix shell nixpkgs#mdbook -c mdbook test docs` → exit 0.

**Acceptance:**
- The three files state the behaviour change with old → new → migration and
  cite the spec/bd per the two-source rule.
- The `multicast`/`scatter_gather` rows in routing.md are byte-identical to
  before (`git diff docs/src/yaml-dsl/step-verbs/routing.md` shows no change
  above the `## recipient_list` heading).
- Both mdbook commands exit 0.
- `cargo xtask lint-doc-links` exits 0 (docs link check).

- [x] 1.3

### Task 1.4: Quality gates + compat-commit artifacts

**Files:**
- none (verification task; may fix gate findings in the files from Tasks
  1.1–1.3)

**Steps:**
1. Run, with `CARGO_TARGET_DIR=/home/shared/tmp/recipient-panic-stop/target`
   and `TMPDIR=/tmp` exported, from the worktree root:
   `cargo build --workspace` (exit 0 required).
2. `cargo fmt --check --all` (exit 0).
3. `cargo clippy -p camel-processor --all-targets -- -D warnings` (exit 0).
4. `cargo test -p camel-processor` (exit 0 — the AGENTS.md component lane).
5. `cargo test --workspace --lib` (exit 0 — local substitute for CI's full
   suite).
6. `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`
   (exit 0).
7. `cargo xtask lint-unwrap` and `cargo xtask lint-secrets` (exit 0 — the
   cheap source gates most likely to trip on new test code).
8. Run the sanctioned local sweep (network/doc gates auto-skip; CI owns
   them): `bash scripts/gates-local.sh` with the same env exports — exit 0
   required. If a lane phase prints `NO LANE for <crate>`, stop and report
   (`camel-processor` has its lane row).
9. Write the exact squash-merge commit message to
   `/home/shared/tmp/recipient-panic-stop/squash-message.txt` (the master
   conductor uses it verbatim at the merge gate):
   subject `fix(processor)!: panicking parallel recipient honours stop_on_exception`
   (71 chars, under the 72 cap)
   with body bullets: the OD-2 rule (panic = failed recipient; early
   termination under `stop_on_exception=true`; primary failure preserved;
   `"recipient task panicked"` classification; cancellation never reported
   as panic), the unchanged `stop_on_exception=false` path, the spec delta
   (segment-outcome-composition, Panicked parallel branch classification),
   and a `BREAKING CHANGE:` footer wrapped at 72 columns:
   `BREAKING CHANGE: under stop_on_exception=true a panicking recipient now`
   `aborts the remaining recipients and fails the step; previously they kept`
   `running and a partial success was possible. Set stop_on_exception=false`
   `(the default) to keep the old behaviour.`
   plus `Bd: rc-u1cak.2`. This satisfies the lint-commits policy (`!:`
   marker + `BREAKING CHANGE:` footer; do NOT avoid the terminology).
10. Report the final size of
   `/home/shared/tmp/recipient-panic-stop/target` via
   `du -sh /home/shared/tmp/recipient-panic-stop/target`.

**Tests:**
- All commands in steps 1–8 are the acceptance evidence; record exit codes.

**Acceptance:**
- Steps 1–8 all exit 0 (record each exit code).
- `/home/shared/tmp/recipient-panic-stop/squash-message.txt` exists, has the
  `!:` subject, the `BREAKING CHANGE:` footer, and `Bd: rc-u1cak.2`.
- Target-dir size reported.

- [x] 1.4
