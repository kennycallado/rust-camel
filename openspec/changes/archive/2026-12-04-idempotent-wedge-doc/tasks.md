# Tasks: idempotent-wedge-doc

Four edits stating and pinning the in-flight cancellation contract
(bd `rc-0hpww`). No production code change, no new dependency. The spec delta
(Task 1.1) is already written and expert-blessed; its task re-runs the
artifact verification (validate + structure + contract points).

## camel-processor + docs

### Task 1.1: Verify the blessed spec delta artifact

**Files:**
- `openspec/changes/idempotent-wedge-doc/specs/eip-idempotency/spec.md` (modified — already written in STAGE 1; verify only)

**Steps:**
1. Run `cd /home/shared/rust-camel-worktrees/idempotent-wedge-doc && openspec validate idempotent-wedge-doc --type change --json` and confirm `items[0].valid == true` with an empty `issues` array.
2. Confirm the delta file contains exactly one `## ADDED Requirements` section with one `### Requirement: Dropped delivery leaves the in-flight marker wedged until restart` and the two scenarios `#### Scenario: dropped delivery future wedges the key with a loud failure` and `#### Scenario: restart discards the in-flight marker without changing the repository`.
3. Confirm the requirement body carries the scoped contract points: marker is process-local state shared by clones; drop between ownership take (`pending` → `in_flight`) and reservation resolution leaves the key in `in_flight`; later deliveries through the same segment or its clones fail with the pending-rollback-recovery error without a repository operation or child execution; retrying through those clones does not clear the marker; a process restart discards the marker without changing repository state; the loud failure is deliberate per ADR-0090 (requeue-on-drop could acknowledge a false duplicate); only `eager: true` is affected, the default mode is lazy.
4. If any step mismatches, STOP and report `spec-drift: <what>` — do not edit the delta to "fix" it.

**Tests:**
- `openspec validate idempotent-wedge-doc --type change --json`: run from the worktree root → assert `"valid": true` and `"failed": 0`.

**Acceptance:**
- `openspec validate idempotent-wedge-doc --type change --json` exits 0 with `valid: true`.
- The delta file is unmodified: `git -C /home/shared/rust-camel-worktrees/idempotent-wedge-doc status --short openspec/changes/idempotent-wedge-doc/specs/` is empty after the task.

- [x] 1.1

### Task 1.2: Add the cancellation-contract paragraph to the module doc

**Files:**
- `crates/camel-processor/src/idempotent_consumer.rs` (modified — doc comment only)

**Steps:**
1. Open `crates/camel-processor/src/idempotent_consumer.rs` and locate the `PendingRollbacks` doc comment starting at `/// Keys whose eager rollback could not be completed…` (line ~123), which documents the `pending` and `in_flight` fields.
2. Append ONE paragraph to that same doc comment, after the existing "Every access is a single critical section…" paragraph and before the `#[derive(Default)]` attribute, with this exact wording (adapted to `///` line prefixes and ≤100-column rustdoc wrapping, keeping the `ADR-0090` and code spans verbatim):
   `# Cancellation contract` followed by: "The marker is process-local. A delivery future dropped between the ownership take (`pending` → `in_flight`) and the resolution of the key's reservation step leaves the key in `in_flight`: while the marker remains, later deliveries of that key through this segment or its clones fail loudly with the pending-rollback-recovery error, and retrying does not clear it. A process restart discards the marker without changing repository state. The loud failure is deliberate (ADR-0090): requeueing the key to `pending` on drop could let a recovery retry race a repository write that outlived the dropped future (redb `spawn_blocking`, a Redis `SET NX` with a lost response) and acknowledge a false duplicate. Only `eager: true` is affected — `pending` is seeded only on the eager failed-rollback path; the default is lazy."
3. Change no code, no field, no function signature, no existing comment line.

**Tests:**
- No behavioural test applies (doc-comment-only). Compile gate: `cargo build -p camel-processor` with `export CARGO_TARGET_DIR=/home/shared/tmp/idempotent-wedge-doc/target` → exit 0.

**Acceptance:**
- `git -C /home/shared/rust-camel-worktrees/idempotent-wedge-doc diff -- crates/camel-processor/src/idempotent_consumer.rs` shows only added `///` lines in the `PendingRollbacks` doc comment.
- The paragraph names ADR-0090, `eager: true` as the only affected mode, and the lazy default.
- `cargo build -p camel-processor` exits 0.

- [x] 1.2

### Task 1.3: Add the operator subsection to the user docs

**Files:**
- `docs/src/eip/idempotent-consumer.md` (modified)

**Steps:**
1. Locate the paragraph beginning "ADR-0099 also sets the eager default." (the pending-rollback recovery paragraph).
2. Immediately AFTER that paragraph and BEFORE the paragraph beginning "Duplicate skips are observable.", insert this exact subsection (markdown, matching the file's existing link style):
   `## Cancellation and the in-flight marker` followed by: "The in-flight marker is process-local. If the delivery future is dropped while it owns a pending-rollback recovery, the key stays in `in_flight`. Every later delivery of that key through the same segment or a clone sharing its marker fails with the recovery-in-progress error. A retry does not clear the marker. Restart the process to clear it. Discarding the marker does not itself change the repository; whether the deduplication keys survive the restart depends on the backend. Do not treat the error as a bug: the step fails loudly on purpose ([ADR-0090](../adr/0090-pre-1.0-compatibility-policy.md)), because restoring the key on drop could acknowledge a delivery whose repository write the dropped future never observed. Only `eager: true` steps have this reservation window; the default is lazy."
3. The link target `../adr/0090-pre-1.0-compatibility-policy.md` is valid: the mdbook `adrs` preprocessor publishes `docs/adr/0090-pre-1.0-compatibility-policy.md` at book path `adr/` (same mechanism as the file's existing `../adr/0099-…` links).
4. Change no other paragraph.

**Tests:**
- No executable test (prose doc). Verify: `cargo xtask lint-doc-links` exits 0 with the new link present.

**Acceptance:**
- The subsection heading is `## Cancellation and the in-flight marker`, placed between the eager-default paragraph and the duplicate-skips paragraph.
- The text does NOT promise a retry will clear the marker and does NOT assert in-process healing; it prescribes restarting the process.
- `cargo xtask lint-doc-links` exits 0.

- [x] 1.3

### Task 1.4: Add the characterization pin test

**Files:**
- `crates/camel-processor/src/idempotent_consumer_tests.rs` (modified — one new test function appended in the "Raced delivery windows (task 1.4)" section, after `raced_delivery_after_removal_before_reservation_fails_loudly`)

**Steps:**
1. Read the existing test `raced_delivery_during_removal_fails_loudly` (`:1643-1727`) for the established handshake pattern (`seed_pending_via_failed_rollback`, `arm_remove_gate`, `OpGateHandle::entered`, bounded `tokio::time::timeout` guards).
2. Append the test `dropped_future_leaves_the_key_wedged_until_restart` (same `#[tokio::test] async fn` shape, `const KEY: &str = "dropped-future-wedge";`), implementing the exact spec below. Reuse existing helpers only — `build_segment_sharing_state`, `build_segment`, `stub_exchange`, `exchange_with_id`, `in_flight_keys`. No new helper types.
3. Do not modify any existing test, `MockRepo`, or gate plumbing.
4. Write the test FIRST, run it, and confirm it passes (characterization pin of current behaviour — there is no implementation step; if it FAILS, STOP and report `pin-test-fails: <assertion>` instead of changing production code).

**Tests:**
- `dropped_future_leaves_the_key_wedged_until_restart`:
  - setup: `let (_seeding_repo, state) = seed_pending_via_failed_rollback(KEY).await;` then a fresh `let repo = Arc::new(MockRepo::new());`, `let mut remove_gate = repo.arm_remove_gate();`, and `let (base, invoked) = build_segment_sharing_state(Arc::clone(&repo), PipelineOutcome::Completed(stub_exchange()), true, true, Arc::clone(&state));`
  - action A: `let mut first = base.clone();` spawn `let task = tokio::spawn(async move { first.run(exchange_with_id(KEY)).await });`; await `remove_gate.entered()` (owner parked inside the gated removal, marker held); then `task.abort();` and await the SAME handle inside a bounded timeout — `let joined = tokio::time::timeout(Duration::from_secs(5), task).await.expect("aborted owner task must finish"); assert!(matches!(&joined, Err(e) if e.is_cancelled()), "the owner join must report cancellation, got {joined:?}");` — cancellation is CONFIRMED before any marker assert (match on `&joined`, not `joined`: matching by value moves the `JoinError` and the `{joined:?}` diagnostic then fails with E0382; discarding the join result instead would let the test pass after a timeout with the owner still parked, and the gate is consumed on entry so the fresh segment would then succeed without cancellation ever having been proven).
  - assert A: `in_flight_keys(&state)` contains `KEY` (the drop left the marker set).
  - action B: a second delivery runs through a clone sharing the marker: `let mut second = base.clone();` run `second.run(exchange_with_id(KEY))` inside `tokio::time::timeout(Duration::from_secs(5), …)`.
  - assert B: the outcome is `PipelineOutcome::Failed(e)` with `e.to_string()` containing `"pending-rollback recovery"` (the loud recovery-in-progress `ProcessorError`).
  - assert C: `invoked.count() == 0` and `repo.ops().await == vec!["remove"]` — the second delivery performed no repository operation of its own and did not run the child.
  - action D: restart simulation — `let (fresh, fresh_invoked) = build_segment(Arc::clone(&repo), PipelineOutcome::Completed(stub_exchange()), true, true);` (fresh default rollback state, shares ONLY the repository; the mock started empty and its remove gate blocks before mutation, so the aborted owner never mutated it).
  - assert D: the fresh delivery inside a 5s timeout is `PipelineOutcome::Completed(_)`, `fresh_invoked.count() == 1` (child ran exactly once), and `repo.contains_key(KEY).await` is true (the fresh segment's reservation add stored the key).
  - command: `cargo test -p camel-processor dropped_future_leaves_the_key_wedged_until_restart` (with `export CARGO_TARGET_DIR=/home/shared/tmp/idempotent-wedge-doc/target`)
  - expected: PASS on arrival — the test pins existing behaviour; there is no production change that could first make it pass.

**Acceptance:**
- The new test passes: `cargo test -p camel-processor dropped_future_leaves_the_key_wedged_until_restart` exits 0.
- The full suite stays green: `cargo test -p camel-processor` exits 0.
- `git -C /home/shared/rust-camel-worktrees/idempotent-wedge-doc diff --stat -- crates/` shows exactly one file changed (`idempotent_consumer_tests.rs`) plus Task 1.2's doc-comment lines in `idempotent_consumer.rs`; no other crate touched.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0.

- [x] 1.4
