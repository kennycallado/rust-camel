# Design: watch-macos-phase-timeout

bd rc-4t6p3 · CI run 51624151626 (push `2e2985339`, main after 828) ·
macOS job 159567113769 · step `Smoke (camel-core lib)`. Failure:
`reload_watcher.rs:1741:13` `condition not met within 5s` in
`one_edit_runs_exactly_one_pass_over_65_folders` (1312 passed / 1 failed;
Linux 5/5 green). Successor of 828 (`rc-dt6wl`,
`ruling-eopus-828-2026-12-24.md`): 828 fixed the pre-edit startup PASS
(assert at the old `:5080`); this failure is a TIMEOUT in one of the
reworked test's three `wait_for_condition` gates, reported by the generic
helper message with no phase information.

## Probe (deliverable 1)

### Question

For each of the three `wait_for_condition` waits in
`one_edit_runs_exactly_one_pass_over_65_folders`, why could macOS (FSEvents,
loaded CI runner) time out where Linux does not, and what is the correct
deterministic contract for that wait?

### Evidence base (all line refs at local main `1b98e9925`)

- Helper `wait_for_condition` (`:1732-1747`): yield-spin, 1ms timeouts, one
  assert at `:1741` — `condition not met within {bound:?}`. No phase. All
  three waits in the failing test route here; CI log `/tmp/mac2.log`
  (`:6087-6101`) shows exactly this message and nothing more.
- Wait sites: `:5172` first idle ack (`witness_rx.borrow().0 >= 1`),
  `:5177-5189` warm-up payload witness (`commit_payloads` contains
  `warmup_body` post-snapshot), `:5228-5235` post-edit witness
  (`pass_count > pass_baseline && edited_seen`). All bounded 5s.
- Sibling test `over_64_folders_settles_zero_passes_in_quiet_window` has the
  same anonymous pattern at `:5047` (first ack).
- Idle ack semantics (`:861-908`): quiesce timer fixed 50ms; ack increments
  `idle_seq` only after a full 50ms window with no received event and the
  overflow flag clear; any received event resets `ack_sent` (`:921-923`).
- Test spawn (`:4953-4980`): real `notify::RecommendedWatcher`
  (`notify::Config::default()`), drain_timeout 50ms, debounce 20ms, watching
  `vec![root]` recursively; ready barrier awaited before return.
- Classify path (`:1263-1328`): Create/Modify/Remove all reload-kinds;
  DevTarget precedence by exact `dev_map.contains_path`, RouteFile by
  extension+root prefix. FSEvents per-file events carry real paths (notify
  8.2.1 `FileEvents | NoDefer`, `latency 0.0`), so both event kinds map.
- Warm-up write (`:5112`, `:5176`): `tracked.jinja` does NOT exist before
  `fs::write` — the warm-up is a create-after-start, not a modify.
- Startup wave (828 design, merged): FSEvents `sinceWhen=SinceNow` samples a
  host-global cursor at stream start; the 65 pre-registration seed writes can
  surface at start as per-file `Modify` flushes (H1), a `MustScanSubDirs` →
  `Flag::Rescan` notice (H2), or a 65-delivery overflow of the 64-slot queue
  driving recovery passes (H3). Bounded, but it runs real passes (each
  recovery: discovery over 65 files + publish + dev-map refresh + pending
  dispatch) BEFORE the first quiet window can fire.

### Per-wait macOS timeout analysis

**Wait 1 — first idle ack (`:5172`), most probable failure.** Its real
meaning on macOS is "the entire bounded startup wave has been processed AND
one 50ms quiet window elapsed". Linux: no startup delivery, ack fires ~100ms
after spawn — 5s is nearly pure slack. macOS: the wave delivers chunks
(spaced under load); every received event resets `ack_sent`, so the ack waits
for the wave to settle; under a loaded runner (FSEvents delivery latency on
shared macos-latest hardware) the settle time can plausibly exceed 5s. The
smoke step runs the full 1313-test suite in ONE `cargo test` invocation
(libtest's own worker threads, not 1313 parallel processes). The 15s bound
chosen in F2 is diagnostic headroom, not a measured macOS requirement.
This wait also absorbs H2 recovery passes and H3 overflow cycles.

**Wait 2 — warm-up payload witness (`:5177`).** Single round trip: write →
FSEvents delivery → DevTarget classify → pending → 20ms debounce → dispatch →
`commit()` reads the file (write already completed, payload matches) → gate.
Timeout here requires either an extreme load tail or a genuinely undelivered
event. Two macOS-specific risk factors: (a) the warm-up is a
CREATE-after-start — the least-trodden FSEvents delivery path (a stream that
just flushed a startup backlog may coalesce or lag the new-path event
against the wave's tail); (b) load tail on delivery+debounce+dispatch.
Currently indistinguishable from wait 1 in CI output.

**Wait 3 — post-edit witness (`:5228`).** Same single round trip, but the
edit is a Modify of an EXISTING file (the modify class is the hypothesized
better-delivered FSEvents event class — unverified on macOS) and the
2s quiet window before it means the loop is parked and idle. Risk is the
generic CI-load tail. Also currently indistinguishable in CI output.

**Which wait actually failed is NOT determinable from the CI log** — that is
precisely the reportable defect. The probe verdict: most probable = wait 1
(it monopolizes all startup-wave time under load); waits 2/3 = load tails or
a real delivery anomaly that CI must now localize BY LABEL. No evidence
points at production code: every mechanism involved is the 828-verified
bounded-wave behavior plus OS delivery latency. Per ruling-828's non-clean
rule, no production change is made or proposed.

### Deterministic contract per wait

- Wait 1: "watcher started, startup wave drained, one quiet window elapsed"
  — condition unchanged; bound must cover loaded-runner wave settle time.
- Wait 2: "a commit observed the COMPLETE warm-up body post-snapshot, and an
  ack strictly newer than that commit's captured epoch drained the epoch"
  (828 fence, unchanged). The write should be a content Modify of a
  pre-existing file so the delivery path is the well-tested one.
- Wait 3: "a reload pass ran with `edited_seen` content observed" +
  strictly-newer-ack drain (unchanged); bound must cover load tail.

## Test fix design (deliverable 2)

All changes inside the `#[cfg(test)]` module of
`crates/camel-core/src/hot_reload/adapters/reload_watcher.rs`. No production
code, no spec/canon edits.

**F1 — phase-labeled waits.** Add `wait_for_condition_named(phase: &'static
str, cond, bound)` next to the existing helper: identical yield-spin
mechanics, panic message `[phase] condition not met within {bound:?}`. The
existing `wait_for_condition` stays for its other callers. Convert exactly
four call sites:

- one-edit test `:5172` → phase `"first-idle-ack after watcher start
  (startup-wave drain)"`;
- one-edit test `:5177` → phase `"warm-up commit payload witness
  (tracked.jinja dev-target commit)"`;
- one-edit test `:5228` → phase `"post-edit reload pass witness
  (pass_count > pass_baseline && edited_seen for route_files[7])"`;
- sibling test `:5047` → phase `"first-idle-ack after watcher start (quiet
  start)"`.

A next macOS CI failure then reports the exact gate, satisfying
ruling-828's "failing assert / counter / phase" follow-up requirement.

**F2 — CI-load bounds.** Raise those four waits 5s → 15s, each with a
one-line justification comment (macOS runner load: FSEvents startup-wave
settle and event round trips can exceed 5s; the headroom is diagnostic, not
a measured macOS requirement; Linux green runs return early, so failure-path
cost only; conditions unchanged; the 828
loop-detector windows stay 2s / 500ms — no contract relaxation, per mission
authorization "timeouts longer only with justification (CI load)").

**F3 — pre-seed `tracked.jinja`.** In the one-edit test, write
`tracked.jinja` (small placeholder body) during the seed phase, BEFORE
watcher registration. PRIMARY rationale — dev-map key alignment: the
`DevTargetMap` classifies via `normalize_path` on both insert
(`from_sources`, `:1146`) and lookup (`contains_path`, `:1155-1158`);
`normalize_path` (`:1224-1247`) canonicalizes ONLY existing paths and its
doc comment names the exact hazard — macOS `/var` vs `/private/var`, where
`tempfile` and notify disagree. With `tracked.jinja` missing at
registration, the map key stays textual `/var/folders/…`; once the file
exists, notify's event path canonicalizes to `/private/var/folders/…` and
`contains_path` can MISS, leaving the warm-up event unclassified (a
plausible direct cause of a wait-2 timeout on macOS). Pre-seeding makes the
key canonicalize identically at registration and at event time. SECONDARY
(unverified, not guaranteed): the warm-up write becomes a content Modify —
plausibly the more reliably delivered FSEvents class; the create-vs-modify
delivery claim is treated as hypothesis, not fact. Fence semantics
unchanged, verified case by case:

- seed-wave commit pre-snapshot: excluded by the `commits_pre_warmup` skip;
- seed-wave commit post-snapshot (late chunk): payload = placeholder ≠
  `warmup_body` → the byte-exact witness gate cannot fire on it;
- seed commit processed AFTER the warm-up write (late delivery): commit
  observes `warmup_body` content → fence opens on a body-observing commit,
  exactly the fence's stated purpose; the strictly-newer-ack drain covers
  that epoch;
- Linux: no startup delivery; the pre-seed is invisible (created before
  registration) and the warm-up write was already Modify-like under inotify.
- The DevTarget classification is a normalized map lookup; with the file
  pre-seeded, registration and event-time keys coincide on every platform.

The pre-seed MAY add startup work on macOS (a DevTarget batch for the seed
file, possibly its own quiet-window cycle) — bounded and absorbed by the
fence; it is not assumed to be exactly one commit.

**F4 — doc comments.** The one-edit test's doc comment gains the phase-label
contract line ("every wait names its phase so CI failure output locates the
gate without local repro"). The sibling test's drain comment gains one line
for its label. No comment deletion.

### Contract preservation (why this is NOT vacuous)

- No assert condition changes; no measurement window changes (2s quiet,
  500ms observation intact); the 828 fences (payload-consistency witness,
  seq-captured-inside-commit, strictly-newer-ack drain, named-counter
  stability asserts, exact `+1`/`+1` attribution) stay byte-identical.
- Longer bounds only widen WHEN a real failure is declared, never what it
  must prove.
- Labels add diagnostic information only.

### Platform/lint compliance

- No new sleeps: the named helper reuses the existing 1ms bounded-yield
  pattern (`lint-test-sleep` surfaces unchanged).
- Every wait stays bounded (`wait_for_condition_named` panics at the bound;
  the two `timeout`-wrapped `wait_for` gates unchanged) —
  `lint-unbounded-wait` clean.
- `probe823` stays deleted; no direct-drive recovery test touched.

## macOS verification (unchanged from 828)

No macOS host in this mission. macOS is checked ONLY on the next macOS
Build + Smoke run after merge. If it still times out, the new label reports
the exact phase (first-idle-ack / warm-up-witness / post-edit-witness) and
the follow-up fixes that gate specifically.

## Test plan (deliverable 3)

- 5x: `cargo test -p camel-core --lib hot_reload::adapters::reload_watcher`
  — expect 69 passed / 0 failed every run, counts equal to main.
- Lanes: `cargo test -p camel-core --test hot_reload`,
  `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`,
  `cargo test -p camel-core --lib --features test-support`,
  `cargo test -p camel-test --features integration-sql --test
  sql_deadline_ordering`.
- Workspace: `cargo build --workspace`, `cargo test --workspace --lib`,
  `cargo clippy -p camel-core --all-targets -- -D warnings`,
  `cargo fmt --check --all`.
- Registry sweep: `bash scripts/gates-local.sh` (transient systemd-run unit,
  polled in-turn; N/A enumeration recorded; abort under 15G disk floor).
- Spec: `openspec validate watch-macos-phase-timeout --type change --json`
  with `skip_specs: true`.
