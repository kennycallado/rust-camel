# Tasks: gate-registry-cover

## Registry

### Task 1.1: add camel-component-redis to doc-build (registry + CI, one commit)

**Files:**
- `AGENTS.md` (modified, `## QUALITY GATES` `doc-build` entry)
- `.github/workflows/docs.yml` (modified, `Build Rustdoc` step + count comment)

**Steps:**
0. Before any edit, run
   `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-component-redis --no-deps`
   on the unmodified tree. If it exits non-zero, STOP: park the mission as
   `blocked: doc` with the rustdoc output and change no product docs.
1. In `AGENTS.md`, append `-p camel-component-redis` to the `doc-build` run
   block, keeping the wrapped-line shape (`... -p camel-xslt` line gains the
   crate before `--no-deps`).
2. In `.github/workflows/docs.yml`, add `-p camel-component-redis \` to the
   `Build Rustdoc` step in the same position.
3. Update the comment above the step from "same eight crates" to "same nine
   crates".
4. Do not touch any other gate or crate set.

**Tests:** (executable spec)
- `cargo xtask lint-gate-parity`: arrange = tree with both sides edited →
  act = run from worktree → assert exit 0 and output `OK`.
- `cargo xtask lint-gate-parity` (negative control, optional run): revert
  only the docs.yml line in a scratch copy → assert the lint reports
  `MISMATCH gate 'doc-build'`. Not committed; may be skipped if the positive
  run is clean and the diff shows both files.
- `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-component-redis --no-deps`:
  arrange = current tree → act = run → assert exit 0.

**Acceptance:**
- Both files carry the crate in the same commit.
- `cargo xtask lint-gate-parity` exits 0.
- redis doc build exits 0.

- [x] 1.1

### Task 1.2: declare the camel-component-seda local lane

**Files:**
- `AGENTS.md` (modified, `## COMPONENT LANES`)

**Steps:**
1. Add the row
   `camel-component-seda | local | cargo test -p camel-component-seda`
   with a one-line comment stating the crate's tests are inline `src/lib.rs`
   `#[cfg(test)]` modules (no `tests/**`).
2. Leave every other lane row untouched; do not re-sort.

**Tests:** (executable spec)
- `bash scripts/gates-lanes-test.sh`: arrange = synthetic fixture trees →
  act = run the suite → assert exit 0. It asserts no fixed row count against
  the real table (verified by reading the suite), so no test edit is needed.
- `GATES_ONLY=lanes bash scripts/gates-local.sh` from a tree touching seda:
  assert the seda row is selected and the command is exactly
  `cargo test -p camel-component-seda`. This is covered by the full sweep in
  Task 1.3 (the tree touches seda because AGENTS.md changed, not seda source;
  the row selection is proven by the lane suite and by direct execution of
  the command below).
- `cargo test -p camel-component-seda`: arrange = current tree → act = run →
  assert exit 0 (lib unit tests + doc tests).

**Acceptance:**
- Row present with mode `local`.
- `bash scripts/gates-lanes-test.sh` exits 0.
- `cargo test -p camel-component-seda` exits 0.

- [x] 1.2

## Verification

### Task 1.3: measure doc-build cost and run the full sweep

**Files:**
- `openspec/changes/gate-registry-cover/` (evidence only; no source files)

**Steps:**
1. Record the cold "before" number: time the 8-crate doc-build command on a
   fresh target dir.
2. Apply Task 1.1, then time the 9-crate command on that same, now-warm
   target dir; the difference from step 1 is the redis-attributable delta.
3. Optional cold "after": time the 9-crate command on a second fresh target
   dir, then delete that dir.
4. State the target dir and its temperature for every number.
5. Run `bash scripts/gates-local.sh` as a transient
   `systemd-run --user --unit=gates-gate-registry-cover --collect` unit and
   poll it in-turn until it exits; record the exit code.
6. Run `openspec validate gate-registry-cover --type change --json`.
7. File a bd follow-up for the `--all-features` doc-build leg,
   `discovered-from:rc-nzjgn`, naming redis's `tls`, `cluster` and `sentinel`
   features.
8. Comment on rc-t1klk that the "integration surface" premise is stale
   (no `tests/**`, so the sweep reports `blocking: 0`).

**Tests:**
- Timing: assert the recorded before/after values are wall-clock seconds from
  shell `date +%s` deltas (this host has no `/usr/bin/time`), with target-dir
  temperature stated for each.
- Sweep: assert exit code 0.

**Acceptance:**
- doc-build before/after recorded in the park, with target-dir/temperature
  conditions stated for each number.
- bd follow-up filed and rc-t1klk commented.
- gates-local sweep exit 0.
- openspec validate exit 0.

- [x] 1.3
