# Design: jms-test-bridge-orphans

## Approach

bd rc-57lfh asks for two things: (1) `jms_test` suite exit leaves ZERO jms-bridge processes, and
(2) shared-pool bridges are terminated deterministically. Mission 779 probed both (evidence in
the mission-779 park, `/home/shared/tmp/jms-test-bridge-orphans/before-census-real.txt`):

- **GroupGuard IS the deterministic mechanism (named per the e_opus ruling).** Since
  `8aee52fb8` "children cannot outlive the parent binary" (2026-10-24, mission 390) — sixteen
  days AFTER rc-57lfh was filed (2026-10-08) — every `BridgeProcess::start` on Unix arms a
  `GroupGuard` (`crates/services/camel-bridge/src/group.rs`): a shell watchdog leads its own
  process group, the bridge joins it via child-side `setpgid`, and a `pipe2(O_CLOEXEC)`
  liveness pipe connects guard and watchdog. The kernel closes the parent's pipe write end on
  EVERY parent exit — normal exit, `exit()`, and SIGKILL alike — so the watchdog sees EOF and
  `SIGKILL`s the whole bridge process group. That is deterministic and cannot be bypassed,
  and it is strictly stronger than a `libc::atexit` hook (atexit does not run on signal
  death). bd's "drop never runs → live orphans" narrative is stale for current main.
- **Probe confirmation (this mission):** a stand-in bridge spawned through the REAL
  `BridgeProcess::start`, `mem::forget`-ed (the exact static-pool shape), was killed 50 ms
  after its parent binary exited (survivor census: none; group gone). A real-suite census on
  unfixed main: `jms_producer_sends_to_activemq` (shared ActiveMQ pool, cached jms-bridge
  0.9.1, Docker broker) passed in 2.97 s and left zero jms-bridge executables alive at t+1 s
  and t+6 s.
- Component-side populated-slot evidence lives in camel-jms's own suite:
  `bridge_pid_accessor_returns_live_child_pid`
  (`crates/components/camel-jms/src/component.rs` ~4250-4267, 4757-4790) installs a REAL
  bridge child and runs `pool.shutdown().await` — cited, not duplicated (mission scope:
  camel-test only; current location `crates/components/camel-jms/src/component.rs:4714`).

So the change delivers criterion 1 as an executable regression pin; criterion 2 is
already met by GroupGuard. Per the ruling, the earlier atexit-registry approach (atexit hook,
`EXIT_KILL_JOBS`/`JOB_OUTCOMES`, `registered_jms_pool` rewiring) is DROPPED: running tokio
inside an `atexit` handler is risky (live harness threads, TLS destructors, exit-hang on
stall) and unnecessary. Explicit pre-exit stop+reap remains OUT of scope; if still wanted it
is a future p4 bd (recorded in the park — not filed by this mission).

Deliverable: ONE new proof-suite binary,
`crates/camel-test/tests/jms_bridge_orphan_census_test.rs` — a REGRESSION TEST that verifies
the existing Runner-pollution-hygiene requirement; it changes no harness behaviour. Run
target: Linux-only (census reads `/proc/<pid>/stat`), feature-gated, OPT-IN via
`cargo test -p camel-test --features integration-tests --test jms_bridge_orphan_census_test`
(it is NOT part of the default `jms_test` CI step, which runs the live suite, nor of the
compile-only lane — it runs where its command is invoked: locally in this mission, and on any
runner that runs that command). Scope of proof: the NORMAL-exit path (the shape `jms_test`
runs take); SIGKILL parent death has dedicated evidence in camel-bridge
(`crates/services/camel-bridge/tests/bridge_exit_path_evidence.rs:947-960`,
`sigkill_parent_cleans_group`). The suite evolved from the mission probe:

- **Child modes** (env-selected; no-op in normal runs): the test re-executes its own binary
  (`--exact`, bounded spawn, `process_group(0)` — the child leads its own group, disjoint
  from the runner's). Mode `guard`: spawn a REAL stand-in bridge via `BridgeProcess::start`
  (ready-line shell script, unreachable broker URL, nothing connects), read the bridge's
  pgrp from `/proc` (the watchdog's group), publish the pidfile BEFORE `mem::forget` (a
  write failure panics while the handle is still owned, so its Drop runs the synchronous
  guard reap path — never the EOF backstop this suite tests), then `mem::forget` the
  process (the shared-pool shape) and exit normally. Mode `plain`: spawn the same stand-in
  with a plain `Command` (NO `process_group(0)` — it INHERITS the isolated re-exec child's
  group), record the stand-in pid + the CHILD's pgid, leak the handle, exit. Both modes
  write one pidfile line for the parent.
- **Parent census** (`census_group_survivors(pgid)`, exclude-only semantics): `kill(-pgid, 0)`
  answers group existence only, and ONLY `ESRCH` establishes absence at the probe — `EPERM`
  or any other probe error must NOT yield an empty list, so the census falls through to
  per-member `/proc/*/stat` enumeration, which classifies: state `Z` (zombie) or `X` (dead)
  → NOT a survivor; ANY other state (`R/S/D/T/...`) → survivor; ENOENT → member gone
  (list-then-read race); ANY other read error → EVIDENCE UNAVAILABLE → the census FAILS
  (unreadable is never absence).
- **Positive test** (`guard` child): poll the census, bounded 10 s, until it reports zero
  non-Z/X members — asserting the GroupGuard EOF backstop on a NORMAL parent exit (the
  shape `jms_test` runs take; SIGKILL parent death is covered separately by camel-bridge's
  `sigkill_parent_cleans_group`). Zero orphans after a run is the canon pass condition
  (`test-determinism` "Runner pollution hygiene in test execution"). Fixture fallback: the
  test installs a VERIFIED drop-guard (see the isolation contract below) that
  cleanup-kills the group on failure (test-scope hygiene only — it never hides a leak:
  the assertion fails first).
- **Negative control (mandatory — a proof that cannot fail is an automatic reject)**: the
  `plain` child spawns the same stand-in WITHOUT the guard; the stand-in INHERITS the
  isolated re-exec child's process group (disjoint from the runner's by construction), and
  the handoff records the stand-in pid + the CHILD's pgid — so pre-handoff cleanup is
  pidfile-independent (killing the child's group always removes the stand-in). A write
  failure kills the child's group in-child. The parent census MUST find the RECORDED
  stand-in pid alive (not merely any group member); otherwise the test fails as a blind
  census. The control then VERIFIED-CLEANUP-KILLs the survivor group and waits, bounded,
  on the zombie-aware census so the suite never leaves orphans behind.
- **Isolation contract (regression-safe fixture)**: the re-exec child runs in its OWN
  process group (`process_group(0)`), disjoint from the runner's group by construction;
  the `plain`-mode stand-in inherits the CHILD's group (so pre-handoff cleanup is
  pidfile-independent: killing the child's group always removes the stand-in), while a
  `guard`-mode bridge lives in the watchdog's group (read from `/proc`, so an attachment
  regression can only ever widen the target to the isolated child's group — never the
  runner's). Every parent-side kill is VERIFIED: `kill_group_verified` refuses to signal
  the runner's own group, refuses groups whose ownership cannot be confirmed via the
  recorded member's `/proc` pgrp, and skips the kill when the recorded member is already
  gone. Kill ordering: kills are delivered FIRST while ownership is still pinned (the
  unreaped leader pins its group ID) or census-verified (an already-reaped leader's group
  is signaled only if the census still finds owned members — an empty group is never
  signaled, its ID may be reused); bounded waits run AFTER all kills. Child reaps and
  group-death waits are deadline-bounded (`wait_child_bounded`, `wait_survivors_bounded` —
  census-based, never inferred from a single member or a probe error); the failure path
  covers BOTH stalled and non-success child exits before panicking.
- **Bounded fallback cleanup everywhere**: `run_child` kills a stalled or failed re-exec
  child (deadline-bounded reap), cleanup-kills the child's group, and cleanup-kills the
  recorded bridge group if the handoff landed before the failure; in `guard` mode the
  pidfile is published BEFORE `mem::forget` (a write failure panics while the handle is
  still owned, so Drop runs the guard reap path — the EOF watchdog is never relied on); in
  `plain` mode the pidfile is written immediately after spawn with
  kill-own-group-on-write-failure. Both parent tests hold a verified drop-guard over
  the group until they finish.
- All waits bounded (`lint-unbounded-wait`); poll loops paced with small sleeps carry
  `allow-test-sleep` annotations where the lint requires them; no free-port probing (the
  stand-in announces a fixed literal port nobody binds).

## Affected crates

- `camel-test`: one new integration test binary `tests/jms_bridge_orphan_census_test.rs`.
  Nothing else — no `camel-bridge` change, no `src/` change, no harness rewiring.

## Architecture boundaries

Test-harness-only addition in `crates/camel-test/tests/`. The mechanism (GroupGuard) belongs to
`camel-bridge` and already exists; this change only pins its zero-orphan contract with an
executable suite and documents it. `skip_specs: true`: the canon
`openspec/specs/test-determinism/spec.md` "Runner pollution hygiene in test execution" already
requires bounded teardown and a zero-orphan pass condition — this change implements/pins an
existing requirement and adds no normative behaviour.

## Phases

Single phase (one coherent slice: the proof suite).
