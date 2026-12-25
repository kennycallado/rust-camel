# Tasks: watch-macos-phase-timeout

Single phase, two tasks. Test-only: everything lands inside the
`#[cfg(test)]` module of `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs`.
Frozen 828 contract is untouched: warm-up fence, payload-consistency witness,
strictly-newer-ack drain, 2s named quiet window, exact +1/+1 attribution, no
assert condition changes, no measurement-window changes.

## camel-core reload_watcher test harness

### Task 1.1: Phase-labeled waits, CI-load bounds, pre-seeded warm-up target

**Files:**
- `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs` (modified, `#[cfg(test)]` module only)

**Steps:**
1. Add `async fn wait_for_condition_named<F>(phase: &'static str, mut cond: F, bound: Duration) where F: FnMut() -> bool` directly below the existing `wait_for_condition` (`:1732`): identical yield-spin loop (evaluate `cond()`; on false, `assert!(std::time::Instant::now() < start + bound, "[{phase}] condition not met within {bound:?}")`; then `tokio::time::timeout(Duration::from_millis(1), tokio::task::yield_now())`). Doc comment: "Yield-spin until `cond` holds or `bound` elapses; the panic names `phase` so CI output locates the failing gate."
2. In `one_edit_runs_exactly_one_pass_over_65_folders`, convert three calls to `wait_for_condition_named` and raise each bound 5s → 15s, each preceded by a one-line justification comment (`macOS CI load: FSEvents startup-wave settle / event round trip can exceed 5s; Linux green runs return early; conditions unchanged`):
   - `:5172` first idle ack → phase `"first-idle-ack after watcher start (startup-wave drain)"`;
   - `:5177` warm-up payload witness → phase `"warm-up commit payload witness (tracked.jinja dev-target commit)"`;
   - `:5228` post-edit witness → phase `"post-edit reload pass witness (pass_count > pass_baseline && edited_seen for route_files[7])"`.
3. Pre-seed the warm-up target in `one_edit_runs_exactly_one_pass_over_65_folders` (NOT the sibling test — it has no `tracked_path` binding): immediately AFTER the existing binding `let tracked_path = root.join("tracked.jinja");` (`:5112`) and still well before watcher construction (`:5160`), add `fs::write(&tracked_path, b"seed\n").expect("seed tracked.jinja");` with comment `Pre-create the warm-up target so the dev-map key canonicalizes identically at registration and event time (normalize_path canonicalizes only existing paths; macOS /var vs /private/var, see design.md F3); delivery-class benefit is an unverified hypothesis.` Keep `warmup_body` and the payload gate exactly as-is.
4. In `over_64_folders_settles_zero_passes_in_quiet_window`, convert the first-ack call (`:5047`) to `wait_for_condition_named` with phase `"first-idle-ack after watcher start (quiet start)"` and bound 15s with the same justification comment.
5. Doc comments: append one line to the one-edit test's doc comment (`:5077-5100` block): "Every wait names its phase, so a macOS CI timeout reports the exact gate." Append one line to the sibling test's drain comment (`:5045-5046`): "The first-ack wait is phase-labeled for CI diagnosis."
6. Temporary forced-timeout check (probe — REVERTED before commit, like 828's RED evidence): for each of the four converted sites, temporarily replace its closure body with `|| false` (bound already shrunk to `Duration::from_millis(1)`) at that site ONLY — shrinking the bound alone does NOT force a timeout because the helper evaluates the predicate before the deadline (`:1736-1744`), and an already-true condition returns immediately. Run that single test and confirm it FAILS with the exact helper panic naming the phase string and `1ms`. All four labels verified individually, then restore BOTH the original predicate and the 15s bound at each site. `git diff` after the probe must show the intended final state only.
7. Verify no other line changed: `git diff --stat` must show exactly this one file; `git diff` must show no change to `FakeReloadTarget`, `commit()`, the fence logic (`:5190-5199`), the stability asserts (`:5206-5225`), the attribution asserts (`:5246-5276`), or the two measurement sleeps (`:5205`, `:5257`).

**Tests:** (executable spec — the suites that exercise the modified code)
- `one_edit_runs_exactly_one_pass_over_65_folders`: setup = pristine worktree at HEAD with Task 1.1 applied; action = `cargo test -p camel-core --lib hot_reload::adapters::reload_watcher::tests::one_edit_runs_exactly_one_pass_over_65_folders`; assert = `test result: ok. 1 passed; 0 failed`.
- `over_64_folders_settles_zero_passes_in_quiet_window`: setup = same tree; action = same command with that test name; assert = `1 passed; 0 failed`.
- full filter suite: action = `cargo test -p camel-core --lib hot_reload::adapters::reload_watcher`; assert = `69 passed; 0 failed` (count identical to main — the change adds no test fn).

**Acceptance:**
- `git diff --stat` shows only `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs`.
- `rg -n "wait_for_condition\(" crates/camel-core/src/hot_reload/adapters/reload_watcher.rs` lists no call inside the body of `one_edit_runs_exactly_one_pass_over_65_folders` or `over_64_folders_settles_zero_passes_in_quiet_window` (the four sites now use the named variant); do NOT match on historical line numbers (they shift when the helper is added); all remaining `wait_for_condition(` callers elsewhere in the module are untouched.
- Every new panic string contains `[{phase}]` via the helper; `rg -n "condition not met within" ` shows the two helper definitions only.
- `cargo fmt --check --all` and `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0.
- `rg -n "probe823" crates/` returns nothing.

- [x] 1.1

### Task 1.2: Targeted proof sweep — 5x filter runs, camel-core lanes, workspace

**Files:** none (verification only; no file modified in this task).

**Steps:**
1. Run 5 consecutive filter runs, capturing each run's own exit status and result line (a bare `tail -1` can read libtest's trailing blank line and masks Cargo's exit status):
   `for i in 1 2 3 4 5; do cargo test -p camel-core --lib hot_reload::adapters::reload_watcher > /tmp/830-run-$i.log 2>&1 || echo "RUN $i CARGO FAILED"; grep -E "^test result:" /tmp/830-run-$i.log; done`
   Every iteration needs BOTH: Cargo exit 0 (no `RUN $i CARGO FAILED` line) and a `test result: ok. 69 passed; 0 failed` line.
2. Lane sweep: `cargo test -p camel-core --test hot_reload`, `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`, `cargo test -p camel-core --lib --features test-support`, `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering` — all exit 0.
3. Workspace sweep: `cargo build --workspace` exit 0; `cargo test --workspace --lib` exit 0.
4. Record the five counts and lane exit codes in the change notes for the park report (do not create new files inside `openspec/changes/watch-macos-phase-timeout/` — the record goes into the bd note at park time).
5. Registry sweep: `bash scripts/gates-local.sh` from the worktree root, run as a transient unit that reports the SERVICE's exit status and requires it to be 0. The systemd user manager has NO Nix devShell environment (no `cargo` on PATH), so the unit must enter `nix develop` from the worktree root (`IN_NIX_SHELL` is not set inside the unit; setting it manually loads nothing):
   `systemd-run --user --wait --collect --unit=gates-watch-macos-phase-timeout bash -c 'cd /home/shared/rust-camel-worktrees/watch-macos-phase-timeout && nix develop -c bash -c "export CARGO_TARGET_DIR=/home/shared/tmp/watch-macos-phase-timeout/target TMPDIR=/home/shared/tmp && bash scripts/gates-local.sh"'`
   Poll the unit inside the same turn until it exits (`systemctl --user is-active gates-watch-macos-phase-timeout` until inactive, then read the status; `journalctl --user -u gates-watch-macos-phase-timeout` for diagnosis); never detach/nohup. Keep `systemd-run --wait`'s exit status as the gate: a nonzero service exit is a PARK, not a pass — CI-owned skips named by the script are recorded as skips, and any gate failing for a pre-existing main-side reason follows the pre-existing-failure exemption (verify on main + bd follow-up + explicit report line). N/A gates (no Rust change in their scope) are enumerated, not silently skipped. Abort and park if free disk < 15G (`df -h /home/shared`).
6. Spec validation: `openspec validate watch-macos-phase-timeout --type change --json` — `valid: true` with `skip_specs: true` (test-only; no production contract change).

**Tests:**
- The five runs and lanes in steps 1-2 ARE the executable spec; each command + expected count/exit code is listed above.

**Acceptance:**
- 5x filter runs: `69 passed; 0 failed` five times.
- All four lane commands exit 0.
- `cargo build --workspace` and `cargo test --workspace --lib` exit 0.
- `bash scripts/gates-local.sh` service exits 0 (a nonzero exit parks the mission; CI-owned skips recorded as skips; pre-existing failures go through the exemption: verify on main + bd follow-up + explicit report line); disk stayed above the 15G floor.
- `openspec validate watch-macos-phase-timeout --type change --json` reports `valid: true`.

- [x] 1.2
