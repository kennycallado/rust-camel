# Tasks: dev-watch-swap-flake

Single-phase change: no `## Phase N` headings (design.md omits "Phases").

All commands run from `/home/shared/rust-camel-worktrees/dev-watch-swap-flake` with
`CARGO_TARGET_DIR=/home/shared/tmp/dev-watch-swap-flake/target` and
`TMPDIR=/home/shared/tmp/dev-watch-swap-flake`. Never build in main.

## camel-test

### Task 1.1: Replace both script mutations with atomic same-directory replacements

**Files:**
- `crates/camel-test/tests/dev_watch_script_test.rs` (modified)
- `openspec/changes/dev-watch-swap-flake/**` (modified: artifacts only)

**Steps:**
1. Add `fn read_publish_log_since(log: &PublishLog, since: usize) -> Vec<(Vec<String>, Vec<String>)>` next to the `PublishLog` alias: take the log lock once and return `guard.get(since..).unwrap_or_default().to_vec()`.
2. In `script_edit_swaps_route_and_restored_content_skips`, define `script_file = harness.project_root.join("scripts/enrich.rhai")`, `staged_file = harness.project_root.join("scripts/enrich.rhai.next")`, and keep `script_path = std::fs::canonicalize(&script_file)` for the published-source assertions.
3. Part (b): snapshot `passes_before_restore = harness.publish_count()`; `std::fs::write(&staged_file, SCRIPT_V1)` then `std::fs::rename(&staged_file, &script_file)`; wait with the existing bounded `wait_for(|| harness.publish_count() > passes_before_restore, WAIT_BOUND)`; read the slice via `read_publish_log_since(&harness.publish_log, passes_before_restore)`; assert no entry's `rebuilt` or `removed` contains `route_id`; then assert `marker(&harness.ctx, "direct:in") == "v1"`.
4. Part (a): `std::fs::write(&staged_file, SCRIPT_V2)` then `std::fs::rename(&staged_file, &script_file)`; keep the existing `wait_for(harness.was_rebuilt)` / `wait_for_marker("v2")` / `route_status == "Started"` / published-source assertions unchanged.
5. Replace the doc comment above the test with the one that states the spec precondition ("without an intervening reload commit"), why two in-place writes cannot hold it (rc-5aiam), and why the rename makes the expectation order-independent.
6. In `partial_success_keeps_failed_route_script_dep`, read the log via `read_publish_log_since(&harness.publish_log, 0)` (same snapshot semantics, no duplicated inline lock).
7. Use `std::fs::rename` only, never `copy` (copy truncates the destination and reopens the intermediate-content race).

**Tests:** (executable spec — name, arrange, act, assert)
- `script_edit_swaps_route_and_restored_content_skips` (keep this exact name): arrange = tempdir project with `routes/doc.yaml` + `scripts/enrich.rhai` = SCRIPT_V1, harness started, marker "v1" and published source asserted; act = stage SCRIPT_V1 in `scripts/enrich.rhai.next` and rename over the script, wait for one pass; assert = every pass recorded at or after the offset has no `route_id` in `rebuilt` or `removed`, marker still "v1", then stage SCRIPT_V2 and rename, and assert `was_rebuilt(route_id)`, marker "v2", status "Started", published source still the same path. Command: `cargo test -p camel-test --test dev_watch_script_test`. Expected before the change: flaky under load (rc-5aiam); a deterministic failure was reproduced only by the injected-gap probe recorded in design.md. Expected after: green.
- `partial_success_keeps_failed_route_script_dep`: unchanged behaviour, still green after switching its log read to the helper. Command: `cargo test -p camel-test --test dev_watch_script_test`.

**Acceptance:**
- `cargo test -p camel-test --test dev_watch_script_test` exits 0 with 2 tests.
- `git diff $(git merge-base HEAD main) --name-only` lists only `crates/camel-test/tests/dev_watch_script_test.rs` (`src`/`tests` surface) and paths under `openspec/changes/dev-watch-swap-flake/`.
- The only new function in the test binary is `read_publish_log_since`; the flaky test keeps its name and its no-swap assertion.
- No `sleep`, no retry loop, no `#[ignore]`, no timeout constant change (`cargo xtask lint-test-sleep` and `cargo xtask lint-unbounded-wait` exit 0).

- [x] 1.1

### Task 1.2: Record determinism evidence (30 consecutive standalone + 30 consecutive under synthetic load, plus the discriminating probe)

**Files:**
- none in the repo (logs under `/home/shared/tmp/dev-watch-swap-flake/evidence-<YYYYmmddTHHMMSS>/`, tallies into the park report only; `design.md` is not edited after the bless)

**Steps:**
1. Create a fresh evidence directory `/home/shared/tmp/dev-watch-swap-flake/evidence-<YYYYmmddTHHMMSS>/` and record `sha256sum crates/camel-test/tests/dev_watch_script_test.rs` in `testfile.sha256` next to the logs. Reuse of older logs is not allowed; a changed test file invalidates the tally.
2. Standalone: loop 30 times over `cargo test -p camel-test --test dev_watch_script_test`, writing `standalone_<n>.log`; count non-zero exits. **Any** non-zero exit resets the consecutive tally to 0: diagnose it, return to Task 1.1 if it touches this change, then restart the 30-run count. Failed runs are never dropped from the record.
3. Synthetic load: start `/home/shared/tmp/dev-watch-swap-flake/load.sh 0 128 4` (128 CPU burners `taskset -c 0 bash -c 'while :; do :; done'` and 4 burners looping `dd if=/dev/zero of=/home/shared/tmp/dev-watch-swap-flake/ioload/f<N> bs=64k count=16 conv=fsync status=none`), all pinned to CPU 0; loop the same command 30 times under `taskset -c 0`, writing `loaded_<n>.log`; apply the same consecutive rule; stop the load with `kill -TERM -<pgid>` and confirm `pgrep -f 'while :'` is empty.
4. Discriminating probe (not committed): copy the fixed test file to `crates/camel-test/tests/zzz_fix_gap_probe.rs`, rename its test, and insert a bounded 700 ms wait between the part-(b) staging `fs::write` and the `fs::rename` — the exact interleaving that produced 10/10 `([route],[])` failures before the fix (design.md table). Run it 10 times with `cargo test -p camel-test --test zzz_fix_gap_probe`, logging `probe_<n>.log`; requirement is 10/10 with **no** `([route],[])` publish (the staging path is unclassified, so the gap cannot open a window). Delete the probe file at the end of this task, before Task 1.3 starts, so neither the sweep nor `lint-test-sleep` sees the 700 ms wait; confirm `git status` shows it gone.
5. Record the two tallies, the probe result, the load shape, `testfile.sha256`, and the failure rule in the park report.

**Tests:**
- The loop itself is the test: each iteration is the binary's two tests. A non-zero exit is a failure; its log tail is kept.
- The probe is the discriminating test: fixed sequence + 700 ms gap → 10/10 no rebuild; the recorded pre-fix sequence + 700 ms gap → 10/10 rebuild (design.md).

**Acceptance:**
- Standalone tally: 30 consecutive passes / 0 failures, logs bound to the recorded test-file sha256.
- Loaded tally: 30 consecutive passes / 0 failures under the exact load shape; burners confirmed gone afterwards.
- Probe tally: 10/10 no rebuild with a 700 ms gap between staging and rename; probe file deleted before Task 1.3.
- `du -sh /home/shared/tmp/dev-watch-swap-flake/target` below 25 G.

- [x] 1.2

### Task 1.3: Run the mission gate table and record exit codes

**Files:**
- none (exit codes into the park report)

**Steps:**
1. With `CARGO_TARGET_DIR` and `TMPDIR` set on every command, run and record exit codes for: `cargo fmt --check --all`; `cargo build --workspace`; the four clippy legs from `AGENTS.md ## QUALITY GATES`; `cargo test -p camel-test --features integration-tests --no-run`; `cargo test -p camel-test --test dev_watch_script_test`; `cargo xtask lint-test-sleep`; `cargo xtask lint-unbounded-wait`; `openspec validate dev-watch-swap-flake --type change --json`.
2. Run the sweep as a transient systemd unit that captures its own exit code (no inherited cwd/PATH from the calling shell):
   `systemd-run --user --unit=gates-dev-watch-swap-flake --collect --working-directory=/home/shared/rust-camel-worktrees/dev-watch-swap-flake --setenv=PATH="$PATH" --setenv=CARGO_TARGET_DIR=/home/shared/tmp/dev-watch-swap-flake/target --setenv=TMPDIR=/home/shared/tmp/dev-watch-swap-flake -- bash -c 'bash scripts/gates-local.sh > /home/shared/tmp/dev-watch-swap-flake/gates.log 2>&1; echo $? > /home/shared/tmp/dev-watch-swap-flake/gates.exit'`.
   Poll `systemctl --user is-active gates-dev-watch-swap-flake` in this turn until it reports inactive, then read `gates.exit` and `gates.log`. `--collect` deletes the unit, so the file is the record.
3. Enumerate every gate from `AGENTS.md ## QUALITY GATES` and mark each run / N/A / pre-existing-failure with its bd id. `lint-commits` is skipped: it fetches `origin/main`.
4. Pre-existing failure rule (one rule, applied to both acceptance bullets below): verify the failure on `main`, cite or file a bd id, rerun the sweep with `GATES_SKIP=<gate>`, and require `gates.exit` = 0 for the recorded run. A non-zero `gates.exit` is acceptable only when every failing gate in `gates.log` maps to a bd id that predates this change.
5. After the sweep, re-check `du -sh /home/shared/tmp/dev-watch-swap-flake/target` against the 25 G cap.

**Tests:**
- Each command's exit status is the assertion; a failure that touches this change loops back to Task 1.1.

**Acceptance:**
- Every listed gate exits 0, is N/A, or is a pre-existing failure handled by step 4 and recorded with its bd id.
- The recorded sweep satisfies step 4: `gates.exit` contains 0, or every failing gate in `gates.log` maps to a pre-dating bd id.
- `gates.log` shows the `camel-test` lane phase.
- `openspec validate` reports `valid: true`.
- Target dir below 25 G after the sweep.

- [x] 1.3

### Task 1.4: Commit the implementation, obtain the holistic review, and park

**Files:**
- `openspec/changes/dev-watch-swap-flake/.review.json` (new)
- `/home/kenny/dev/rust-camel/.opencode/fleet/inbox/dev-watch-swap-flake-parked.json` (new)

**Steps:**
1. Commit the implementation locally: `git add crates/camel-test/tests/dev_watch_script_test.rs openspec/changes/dev-watch-swap-flake`, then a caveman-commit message whose body cites `Bd: rc-5aiam`. Record the short sha as `IMPL_SHA`. No push, tag or merge.
2. Dispatch the holistic review to `@experts/e_opus` with `git diff $(git merge-base HEAD main)..IMPL_SHA`, the blessed proposal/design, the canonical spec passage, and the bless hash. The reviewer returns `APPROVE` | `APPROVE-WITH-FINDINGS` | `REJECT`. The worker applies findings but never writes the verdict; record the dispatch session ID.
3. **Evidence invalidation:** if an accepted finding changes `crates/camel-test/tests/dev_watch_script_test.rs`, the Task 1.2 and 1.3 evidence is void. Rerun 1.2 with a fresh `evidence-<timestamp>/` directory, rerun 1.3, commit the amended implementation, and redo the review against the new `IMPL_SHA`.
4. Write `.review.json` in the change directory: `verdict`, `reviewer: "@experts/e_opus"`, `session` (dispatch session id), `scope: "holistic-whole-change"`, `impl_commits: ["<IMPL_SHA> <subject>"]`, bless hash, `family_separation: "none — glm family exhausted until 2026-11-30T22:29Z; e_opus is both blesser and reviewer"`, and findings with resolutions.
5. Commit `.review.json` in a second local commit (caveman-commit; body may cite `Bd: rc-5aiam`). The park lists both shas.
6. Write the park JSON with: branch and commit list (`IMPL_SHA` plus the review commit), the full gate table (exit codes, N/A and skip reasons), the mechanism evidence (design.md table plus the probe result), the 30+30 tallies with `testfile.sha256`, the substitution note (`e_opus` for `e_gpt`; reviewer separation impossible), `skip_specs: true` with the `.openspec.yaml` reason, `deferred-to-CI` as an explicit list (default-skipped gates `lint-commits`, `doc-guide-test`, `cargo-audit`, `audit`, plus the `camel-test` docker lanes run only under `GATES_LANES=all`), and the statement that no production behaviour changed.
7. Do not run `openspec archive`; no worktree cleanup (the master merges and archives).

**Tests:**
- `.review.json` parses as JSON and `git cat-file -e <IMPL_SHA>` succeeds.
- `git show HEAD:crates/camel-test/tests/dev_watch_script_test.rs | sha256sum` equals the `testfile.sha256` cited in the park.

**Acceptance:**
- `git status --short` empty after the second commit.
- No push, tag, merge or `openspec archive` executed.
- Park file exists at the absolute path above with every mission-listed field, including the explicit `deferred-to-CI` list and `skip_specs`.

- [x] 1.4
