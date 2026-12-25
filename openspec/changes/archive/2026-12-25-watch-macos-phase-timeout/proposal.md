# Proposal: watch-macos-phase-timeout

bd rc-4t6p3 · CI run 51624151626 · macOS Build + Smoke job 159567113769 ·
step `Smoke (camel-core lib)`.

## Why

`one_edit_runs_exactly_one_pass_over_65_folders` panicked at
`crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:1741:13`
(`condition not met within 5s`) on macOS while Linux passed 5/5. The message
comes from the shared `wait_for_condition` helper, and the test has THREE
unlabeled call sites (first-idle-ack `:5172`, warm-up commit payload witness
`:5177`, post-edit pass+`edited_seen` witness `:5228`), so the CI log cannot
say which phase timed out. Ruling-eopus-828 requires exactly this for any
follow-up failure: a report naming the failing assert, the counter and the
phase. The sibling test `over_64_folders_settles_zero_passes_in_quiet_window`
has the same anonymous first-ack wait (`:5047`).

## What Changes

Test-only changes inside `#[cfg(test)]` in camel-core's
`hot_reload/adapters/reload_watcher.rs`:

1. A phase-labeled `wait_for_condition` variant whose panic message names the
   failing gate; the four anonymous call sites above use it with distinctive
   phase labels.
2. CI-load-justified bound raise (5s → 15s) for those four waits only;
   conditions unchanged, the 828 fences unchanged, the loop-detector
   measurement windows (2s quiet, 500ms observation) unchanged.
3. Pre-seed `tracked.jinja` before watcher start in the one-edit test: the
   primary rationale is dev-map key alignment (`normalize_path` canonicalizes
   only existing paths; macOS `/var` vs `/private/var` divergence could leave
   the registered key textual while event paths canonicalize, so the warm-up
   event would not classify as DevTarget); the fence semantics are unchanged.
4. Test doc comments gain the phase-label contract line.

Explicitly excluded: any production (non-test) code change, spec/canon
edits, revert of 828, changes to the other reload_watcher tests' contracts.

## Acceptance criteria

- Every wait in the two idle-seam tests panics with a message naming its
  phase, so a macOS CI failure locates the gate without local repro.
- `cargo test -p camel-core --lib
  hot_reload::adapters::reload_watcher` 5x consecutive: 69 passed / 0 failed
  each run (counts unchanged from main).
- camel-core lanes (hot_reload, hexagonal boundaries, `--features
  test-support`), `sql_deadline_ordering`, `cargo build --workspace`,
  `cargo test --workspace --lib`, clippy/fmt and the registry sweep pass.
- `openspec validate` passes with `skip_specs: true` (test-only).

## Risk budget

Acceptable: longer failure-path waits on Linux CI (green runs return early);
the pre-seeded file may add startup work on macOS (absorbed by the fence);
temporary forced-timeout probe runs during Task 1.1 (reverted before
commit). Out of bounds: weakening any 828 assert (fence, payload
witness, strictly-newer-ack drain, quiet window, exact +1/+1 attribution),
production edits, macOS claims from this Linux host.

## Spec impact

None. Test-only; `skip_specs: true`; the frozen `cli-dev-watch` canon
(drain-before-observation, exactly-one-pass-for-a-settled-edit) is untouched.

Affected crates: camel-core (tests only).
