# Proposal: watch-macos-startup-pass

## Why

CI run 51579165438 (push 4bafae328), macOS Build + Smoke job 159416609921,
step `Smoke (camel-core lib)` (`cargo test -p camel-core --lib`, macos-latest)
exited 101:

```
test hot_reload::adapters::reload_watcher::tests::one_edit_runs_exactly_one_pass_over_65_folders ... FAILED
panicked at crates/camel-core/src/hot_reload/adapters/reload_watcher.rs:5080:9:
assertion `left == right` failed: no reload pass may run before the edit
  left: 1
  right: 0
```

Introduced by mission 823 (`f08f4f81d`, rc-95r90 hot-reload loop fix). On
Linux the test passes 5/5. The probe (design.md) pins the mechanism class:
notify 8.2.1's FSEvents backend (`sinceWhen = kFSEventStreamEventIdSinceNow`,
`latency = 0.0`, `FileEvents | NoDefer`) can surface, at stream start, the
route-yaml writes the test seeds immediately before watcher registration.
Three hypotheses — all consistent with the CI evidence, which cannot
distinguish them: (H1) a per-file Modify flush of the pre-registration seed
writes classifying as route-file events; (H2) a
`kFSEventStreamEventFlagMustScanSubDirs` notice that notify maps to
`Flag::Rescan`, arming the spec-defined rescan recovery; (H3) the 65
eligible deliveries overflowing the 64-slot event queue, arming the same
recovery plus a queued batch. Any of the three runs one or more BOUNDED
startup passes (the wave is finite; reads emit no events). The pass that CI
observed provably preceded the baseline read (the read is ack-gated);
whether the wave fully settled before that ack — or additional chunks
followed it — is not proven by CI and is exactly what the reworked test's
witnessed fence and stability window enforce instead of assume. The test's
absolute precondition `pass_baseline == 0` (and `discovery_baseline == 0`)
taken after the ack is therefore not a valid platform invariant on macOS;
it happens to hold on Linux because inotify delivers no
historical/startup events.

The probe verdict is: legitimate bounded startup wave on FSEvents — NOT a
product loop regression. Product behaviour stays inside the frozen spec
(source-side CRMR filter, `Flag::Rescan` recovery, 6th-consecutive recovery
backoff, quiet window drains prior work). The reworked test ENFORCES the
post-drain stability invariant itself instead of assuming it.

## What Changes

- Test-only, one file:
  `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs` (`#[cfg(test)]`
  module only).
- `one_edit_runs_exactly_one_pass_over_65_folders` establishes a
  deterministic drained baseline behind a COMMITS-WITNESSED warm-up fence:
  the warm-up edit targets the route's `DevTarget` source (`tracked.jinja`),
  whose dispatch commit (`FakeReloadTarget.commits`) is the path-specific,
  event-identity witness; the fence opens only on a strictly newer idle ack
  (captured at the witness observation inside the serialized loop), which is
  immune to unrelated stale acks and valid under rescan-only delivery.
  After the fence: baselines, a 2 s post-drain quiet window asserting no
  counter movement, then the real edit with witnessed exact-once deltas
  (details and the assertion inventory live in design.md §Test fix design
  and tasks.md Task 1.1).
- The sibling `over_64_folders_settles_zero_passes_in_quiet_window` shares the
  identical absolute-zero-after-ack precondition and the identical macOS
  exposure; it passed the failing run while the one_edit test failed, for
  reasons CI cannot determine (separate watcher instance, separate stream).
  It is hardened the same way: absolute zero-pass/zero-discovery asserts
  after the ack become counter-stability asserts across the post-drain
  quiet window (no warm-up — its contract is zero triggers).
- Temporary, reverted-before-commit loop-detector proofs drive REAL pipeline
  events (a late single write; repeated background writes; warm-up delivery
  held at test-only ingress while an unrelated ack fires) so the post-drain
  stability assertion and the fence closure are proven against the actual
  classify→batch→pass path, not a counter mutation.
- A documented platform comment at the fix site states the FSEvents
  mechanism and why the drained-ack baseline preserves the 823 contract.
- Excluded: no production code changes (`run_reload_loop`,
  `forward_watch_event`, `classify_event`, idle seam untouched), no new
  public API, no `probe823` resurrection (stays deleted), no sleeps beyond the
  existing measurement windows, no `#[ignore]`, no thread pinning, no
  loosened one-edit-one-pass contract, no `docs/**`, no CI changes.

Affected crates: `camel-core` (tests only).

Evidence location: the proof record (`proof-watch-macos-startup-pass.md`)
is committed at the WORKTREE ROOT — deliberately OUTSIDE the hashed change
directory, because any file added inside `openspec/changes/<name>/` after
the bless changes the bless hash and blocks a resumed `/opsx:apply` (the
hash excludes only `.bless.json`/`.review.json`). bd rc-dt6wl links it.

Spec impact: none — test-only change, no requirement or scenario changes to
the frozen `cli-dev-watch` canon; `skip_specs: true` is set in
`.openspec.yaml`. No delta spec is authored and archive must not modify the
spec canon beyond filing the change.

## Acceptance criteria

- Both idle-seam tests keep their names and their loop-detection strength:
  if the >64-folder overflow-recovery loop from rc-95r90 is reintroduced,
  pass counts climb after a drained ack and the quiet-window stability
  assertions fail (RED->GREEN evidence from 823 carries over; rationale in
  design.md).
- `cargo test -p camel-core --lib hot_reload::adapters::reload_watcher`
  passes 5 consecutive runs locally with zero flakes.
- camel-core lanes per AGENTS.md pass: `--test hot_reload`,
  `--test hexagonal_architecture_boundaries_test`, `--lib --features
  test-support`, and the camel-test `sql_deadline_ordering` row.
- `openspec validate watch-macos-startup-pass --type change --json` passes.
- AGENTS.md gate registry green locally (N/A gates enumerated), including
  `cargo build --workspace`, `cargo test --workspace --lib`, clippy
  `-p camel-core --all-targets -- -D warnings`, fmt, and
  `bash scripts/gates-local.sh`.

## Risk budget

- Acceptable: replacing absolute zero-counters after the first ack with
  baseline-after-drained-settle + stability windows. The one-edit-one-pass
  and no-loop contracts are asserted exactly as strongly as before, relative
  to a settled baseline; the edit's exact-once assertions are unchanged.
- Acceptable: hardening the sibling test (same mechanism, same file, same
  assertions shape) — leaving it would leave the identical flake one cursor
  race away on macOS CI.
- Out of bounds: production watcher/loop changes, new public API, test
  parallelism/thread-count tweaks, retry loops, weakening exact-once
  assertions, spec canon edits.

Bd: rc-dt6wl
