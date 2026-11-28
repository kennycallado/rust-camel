# Tasks: redis-doc-links

The 12 doc links named by `rc-ys8we` were fixed on main in `82669850d` before
mission 647 started; the default-feature acceptance command is already green.
One link of the same class remains in feature-gated code and is fixed here,
then the crate is swept in both feature configurations. Worker cwd is the
worktree `/home/shared/rust-camel-worktrees/redis-doc-links`; export
`CARGO_TARGET_DIR=/home/shared/tmp/redis-doc-links/target` in every cargo
command. Never run cargo in the main checkout.

## camel-component-redis

### Task 1.1: Prove the default-feature doc gate on a cold target, twice

**Files:**
- None modified. Logs go to `/home/shared/tmp/redis-doc-links/` (outside the repo).

**Steps:**
1. `export CARGO_TARGET_DIR=/home/shared/tmp/redis-doc-links/target`.
2. `cargo clean -p camel-component-redis`.
3. `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-component-redis --no-deps > /home/shared/tmp/redis-doc-links/doc-clean-1.log 2>&1; echo $?`.
4. Run the same command again immediately into `doc-clean-2.log` (proves no stale rustdoc cache hides a warning).
5. Inspect both logs; do not edit any repo file.

**Tests:** (executable spec)
- `doc_gate_cold`: arrange: step 2 (crate clean) → act: step 3 → assert: exit code 0 and the log contains `Documenting camel-component-redis` and no `private_intra_doc_links` and no line starting `warning:`.
- `doc_gate_second`: arrange: step 3 completed → act: step 4 → assert: exit code 0, same log assertions as `doc_gate_cold`.
- `source_tree_untouched`: act: `git status --porcelain -- crates/` → assert: empty.

**Acceptance:**
- Both doc runs exit 0 from a cold target.
- Neither log contains a rustdoc warning.
- `crates/` is untouched.

- [x] 1.1

### Task 1.2: Negative control — the default-feature lint is armed

**Files:**
- `crates/components/camel-redis/src/commands/mod.rs` (temporary edit, reverted)
- `crates/components/camel-redis/src/transport_error.rs` (temporary edit, reverted)

**Steps:**
1. Back up both files to `/home/shared/tmp/redis-doc-links/` before editing.
2. In `commands/mod.rs` line 575, change ``` `reply_to_body` ``` to `` [`reply_to_body`] ``.
3. Run the default-feature doc command (same env as task 1.1) into `doc-probe-commands.log`; record the exit code.
4. Restore `commands/mod.rs` from the backup.
5. In `transport_error.rs` line 618, change ``` `BatchEntryError` ``` to `` [`BatchEntryError`] ``.
6. Run the doc command into `doc-probe-transport.log`; record the exit code.
7. Restore `transport_error.rs` from the backup.
8. Run `git status --porcelain` and confirm no source file is modified.

**Tests:** (executable spec)
- `negative_control_commands`: arrange: step 2 → act: step 3 → assert: exit code 101 and the log contains `links to private item` and `reply_to_body`; then step 4 restores the file byte-for-byte (`git diff -- crates/components/camel-redis/src/commands/mod.rs` empty).
- `negative_control_transport`: arrange: step 5 → act: step 6 → assert: exit code 101 and the log contains `links to private item` and `BatchEntryError`; then step 7 restores the file byte-for-byte (`git diff -- crates/components/camel-redis/src/transport_error.rs` empty).
- `tree_clean_after_probes`: act: step 8 → assert: only `openspec/changes/redis-doc-links/` entries appear under `??`; no `M` line under `crates/`.

**Acceptance:**
- Both probes fail with `private_intra_doc_links` exactly as expected, proving the green runs in task 1.1 are not vacuous.
- Final source tree is byte-identical to HEAD.

- [x] 1.2

### Task 1.3: Fix the feature-gated link (red first) and prove all-features green

**Files:**
- `crates/components/camel-redis/src/topology.rs` (modified, line 394)

**Steps:**
1. Red: run `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-component-redis --no-deps --all-features > /home/shared/tmp/redis-doc-links/doc-allfeat-1.log 2>&1; echo $?` on the unfixed tree. Expected: exit 101, `public documentation for 'new_with_ca' links to private item 'StandaloneTopology::new_with_ca'`.
2. At `topology.rs:394`, change `` [`StandaloneTopology::new_with_ca`] `` to ``` `StandaloneTopology::new_with_ca` ```. Touch nothing else; do not change visibility (the target at line 75 is `pub(crate) fn`).
3. Green: run the same command into `doc-allfeat-2.log`; expected exit 0.
4. Run it once more into `doc-allfeat-3.log` to confirm the cached run is also clean.
5. `git diff -- crates/components/camel-redis/src/topology.rs` must show exactly one changed `///` line.

**Tests:** (executable spec)
- `all_features_doc_red`: arrange: unfixed tree → act: step 1 → assert: exit code 101, log contains `links to private item` and `StandaloneTopology::new_with_ca`.
- `all_features_doc_green`: arrange: step 2 applied → act: step 3 → assert: exit code 0 and no `warning:` line.
- `all_features_doc_cached`: act: step 4 → assert: exit code 0.
- `fix_is_one_doc_line`: act: step 5 → assert: diff contains exactly one `+` and one `-` line, both starting with `///`, and no other file changes.

**Acceptance:**
- The all-features build goes from exit 101 to exit 0 with a one-line doc-comment edit.
- No visibility, allow, or behaviour change.
- The prose still explains the fail-closed CA gate through plain code spans.

- [x] 1.3

### Task 1.4: Sweep both configurations, compile the tests, assert the exact diff

**Files:**
- None modified.

**Steps:**
1. `cargo test -p camel-component-redis --no-run > /home/shared/tmp/redis-doc-links/test-no-run.log 2>&1; echo $?`.
2. Treat the task 1.1 default-feature run and the task 1.3 all-features run as the whole-crate sweep: together they cover every public item in the crate, including `#[cfg(feature = "sentinel"/"tls"/"cluster")]` items.
3. `git diff be3e6a26c -- crates/ scripts/ --stat` → assert: exactly `1 file changed, 1 insertion(+), 1 deletion(-)`, and the file is `crates/components/camel-redis/src/topology.rs`.
4. `git diff be3e6a26c -- crates/ scripts/ | grep -E '^\+.*\bpub\b'` → assert: empty (no visibility widening).
5. `git diff be3e6a26c -- crates/ scripts/ | grep -E '^\+.*(allow\(rustdoc::|doc\(hidden\))'` → assert: empty (no suppression).
6. `git status --porcelain` → assert: the only entries are under `openspec/changes/redis-doc-links/`.

**Tests:** (executable spec)
- `crate_test_compile`: act: step 1 → assert: exit code 0; log contains `Finished` and no `error[`.
- `sweep_default_and_all_features`: act: inspect `doc-clean-1.log` and `doc-allfeat-2.log` → assert: both exit 0, 0 occurrences of `private_intra_doc_links`, 0 warnings.
- `exact_diff`: act: steps 3-5 → assert: exactly one doc line changed in `topology.rs`, no added `pub`, no added rustdoc allow/doc(hidden).
- `tree_clean`: act: step 6 → assert: only the OpenSpec change directory is untracked/modified.

**Acceptance:**
- Both feature configurations document the crate with zero warnings.
- The crate's test target compiles.
- The only source change is `topology.rs:394` (one `///` line).

- [x] 1.4

### Task 1.5: File the `doc-build` gate-coverage follow-up and record the finding

**Files:**
- None in the repo. bd changes go through the repo root
  `/home/kenny/dev/rust-camel` (never from the worktree).

**Steps:**
1. From `/home/kenny/dev/rust-camel`, create the follow-up with the idempotent wrapper:
   `bash scripts/bd-create-idempotent.sh "doc-build gate: cover camel-component-redis" -t chore -p 2 --deps discovered-from:rc-ys8we --description "<text>" --acceptance "<text>"`.
   The description must contain the exact one-line change: add
   `-p camel-component-redis` to the `doc-build` run line in `AGENTS.md`
   (`RUSTDOCFLAGS="-D warnings" cargo doc -p camel-api ... -p camel-xslt --no-deps`),
   note the crate is green on main at `be3e6a26c` after the topology fix, and
   note the caveat that the gate runs default features, so feature-gated docs
   (the class fixed at `topology.rs:394`) stay unchecked. The acceptance must
   say: gate passes with the extra `-p` and the list stays one line.
2. Comment on `rc-ys8we` from the repo root:
   `bd comment rc-ys8we "Mission 647: default-feature acceptance command exits 0 on main be3e6a26c; the 12 links were already downgraded to code spans in 82669850d (2026-11-21). The all-features sweep found one more private link at topology.rs:394, fixed here. Gate-coverage follow-up: <new id>."`
3. Record the new bd id for the park report.

**Tests:** (executable spec)
- `followup_created`: arrange: step 1 → act: `bd show <new-id> --json` from the repo root → assert: status `open`, priority 2, dependency `discovered-from:rc-ys8we`, and description contains `-p camel-component-redis`.
- `ticket_commented`: act: `bd comments rc-ys8we` → assert: the newest comment contains `be3e6a26c`, `82669850d`, and `topology.rs:394`.

**Acceptance:**
- Exactly one open follow-up bd exists (the idempotent wrapper prevents duplicates).
- `rc-ys8we` carries the verification comment with the commit that fixed the original links and the remaining feature-gated finding.
- The bd id is recorded for the park.

- [x] 1.5
